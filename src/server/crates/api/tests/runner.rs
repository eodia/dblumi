//! End-to-end tests of the datasets and of the server-side run
//! (`{BASE}/datasets`, `{BASE}/run`), against a local HTTP server.

use axum::{
    body::Body,
    extract::Request as AxumRequest,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::IntoResponse,
    routing::{any, post},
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
    owner_id: String,
    owner: String,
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

async fn setup() -> Ctx {
    let state = AppState::new(Config::for_tests(), Db::open_test());
    let app = dblumi_engine::routes().merge(dblumi_api::routes()).with_state(state.clone());
    let (owner_id, owner) = add_user(&state, "owner@example.com", "admin").await;
    Ctx { app, state, owner_id, owner }
}

impl Ctx {
    async fn raw(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, HeaderMap, String) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let body = body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty);
        let res = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn call(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, text) = self.raw(method, uri, token, body).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn collection(&self, base_url: &str) -> String {
        let (status, res) = self
            .call(Method::POST, "/api/v1/connections", &self.owner, Some(json!({ "name": "Shop & co", "driver": "http", "host": base_url })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        res["connection"]["id"].as_str().unwrap().to_string()
    }

    async fn request(&self, base: &str, name: &str, folder: Option<&str>, spec: Value) -> String {
        let (status, res) = self.call(Method::POST, &format!("{base}/requests"), &self.owner, Some(json!({ "name": name, "folderId": folder, "spec": spec }))).await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        res["request"]["id"].as_str().unwrap().to_string()
    }
}

/// `/login` gives a token from the posted user, `/me` checks it.
async fn target() -> String {
    async fn login(req: AxumRequest) -> impl IntoResponse {
        let body = req.into_body().collect().await.unwrap().to_bytes();
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let user = v["user"].as_str().unwrap_or("").to_string();
        let mut h = HeaderMap::new();
        h.insert("x-request-id", "r-1".parse().unwrap());
        (h, axum::Json(json!({ "token": format!("tok-{user}"), "roles": ["a", "b"] })))
    }
    async fn me(headers: HeaderMap) -> impl IntoResponse {
        let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        match auth.strip_prefix("Bearer tok-") {
            Some(user) => (StatusCode::OK, axum::Json(json!({ "user": user }))),
            None => (StatusCode::UNAUTHORIZED, axum::Json(json!({ "error": "no" }))),
        }
    }
    let app = Router::new().route("/login", post(login)).route("/me", any(me)).route("/remove", any(|| async { StatusCode::NO_CONTENT }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn datasets_are_stored_checked_and_scoped() {
    let ctx = setup().await;
    let id = ctx.collection("https://api.example.com").await;
    let base = format!("/api/v1/api-collections/{id}");

    let (status, res) = ctx
        .call(Method::POST, &format!("{base}/datasets"), &ctx.owner, Some(json!({ "name": "Users", "columns": ["user", "n"], "rows": [["ann", 1], ["bob", true]] })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let did = res["id"].as_str().unwrap().to_string();
    assert_eq!(res["rows"], json!([["ann", "1"], ["bob", "true"]]));

    let (_, list) = ctx.call(Method::GET, &format!("{base}/datasets"), &ctx.owner, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["rowCount"], 2);
    assert_eq!(list[0]["columns"], json!(["user", "n"]));
    assert!(list[0].get("rows").is_none());

    let (status, res) = ctx.call(Method::POST, &format!("{base}/datasets"), &ctx.owner, Some(json!({ "name": "Bad", "columns": ["a", "a"], "rows": [] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    let (status, _) = ctx.call(Method::POST, &format!("{base}/datasets"), &ctx.owner, Some(json!({ "name": "Bad", "columns": ["a"], "rows": [["1", "2"]] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let rows: Vec<Value> = (0..10_001).map(|i| json!([i.to_string()])).collect();
    let (status, _) = ctx.call(Method::POST, &format!("{base}/datasets"), &ctx.owner, Some(json!({ "name": "Big", "columns": ["a"], "rows": rows }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, res) = ctx.call(Method::PUT, &format!("{base}/datasets/{did}"), &ctx.owner, Some(json!({ "name": "Users 2", "rows": [["cat", "3"]] }))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["name"], "Users 2");
    assert_eq!(res["rows"], json!([["cat", "3"]]));
    let (status, _) = ctx.call(Method::PUT, &format!("{base}/datasets/{did}"), &ctx.owner, Some(json!({ "columns": ["only"] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "columns change without rows");

    // A reader sees them but cannot change them; a stranger does not see them.
    let (reader_id, reader) = add_user(&ctx.state, "reader@example.com", "user").await;
    let (_, stranger) = add_user(&ctx.state, "stranger@example.com", "user").await;
    let cid = id.clone();
    ctx.state
        .db
        .call(move |c| {
            c.execute("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Readers', 'custom', '', '')", &[])?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![reader_id])?;
            c.execute("INSERT INTO data_permissions (id, group_id, connection_id, access, updated_at) VALUES ('d1', 'g1', ?, 'read', '')", params![cid])?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, res) = ctx.call(Method::GET, &format!("{base}/datasets/{did}"), &reader, None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/datasets/{did}"), &reader, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = ctx.call(Method::GET, &format!("{base}/datasets"), &stranger, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/datasets/{did}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ctx.call(Method::GET, &format!("{base}/datasets/{did}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn collections_run_on_the_server() {
    let ctx = setup().await;
    let server = target().await;
    let id = ctx.collection(&server).await;
    let base = format!("/api/v1/api-collections/{id}");

    let (_, folder) = ctx.call(Method::POST, &format!("{base}/folders"), &ctx.owner, Some(json!({ "name": "Account" }))).await;
    let folder = folder["folder"]["id"].as_str().unwrap().to_string();
    let login = ctx
        .request(
            &base,
            "Login",
            None,
            json!({
                "method": "POST", "url": "{{baseUrl}}/login",
                "headers": [{ "name": "Content-Type", "value": "application/json", "enabled": true }],
                "body": { "mode": "json", "content": "{\"user\": \"{{user}}\"}" },
                "vars": { "post": [
                    { "name": "token", "value": "res.body.token", "enabled": true },
                    { "name": "rid", "value": "res.headers['X-Request-Id']", "enabled": true },
                ] },
                "asserts": [
                    { "expr": "res.status", "op": "eq", "value": "200", "enabled": true },
                    { "expr": "res.body.roles", "op": "length", "value": "2", "enabled": true },
                    { "expr": "rid", "op": "eq", "value": "r-1", "enabled": true },
                ],
            }),
        )
        .await;
    let me = ctx
        .request(
            &base,
            "Me",
            Some(&folder),
            json!({
                "method": "GET", "url": "{{baseUrl}}/me",
                "headers": [{ "name": "Authorization", "value": "Bearer {{token}}", "enabled": true }],
                "asserts": [{ "expr": "res.body.user", "op": "eq", "value": "{{user}}", "enabled": true }],
                "tests": "test('x', () => {})",
            }),
        )
        .await;
    let remove = ctx.request(&base, "Remove", Some(&folder), json!({ "method": "DELETE", "url": "{{baseUrl}}/remove" })).await;

    // Default: one iteration, `user` from the collection, JSON report.
    let (status, res) = ctx.call(Method::PUT, &format!("{base}/spec"), &ctx.owner, Some(json!({ "spec": { "vars": [{ "name": "user", "value": "zed" }] } }))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, report) = ctx.call(Method::POST, &format!("{base}/run"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["summary"], json!({ "requests": 3, "passed": 3, "failed": 0, "skipped": 0, "asserts": 4, "assertsPassed": 4 }), "{report}");
    let ids: Vec<&str> = report["results"].as_array().unwrap().iter().map(|r| r["requestId"].as_str().unwrap()).collect();
    assert_eq!(ids, [login.as_str(), me.as_str(), remove.as_str()]);
    assert_eq!(report["results"][1]["status"], 200);
    assert_eq!(report["warnings"], json!(["Scripts JavaScript ignorés côté serveur : Me"]));

    // A dataset: one iteration per row, its columns above the collection's variables.
    let (_, ds) = ctx
        .call(Method::POST, &format!("{base}/datasets"), &ctx.owner, Some(json!({ "name": "Users", "columns": ["user"], "rows": [["ann"], ["bob"]] })))
        .await;
    let did = ds["id"].as_str().unwrap();
    let (_, report) = ctx
        .call(Method::POST, &format!("{base}/run"), &ctx.owner, Some(json!({ "datasetId": did, "iterations": 7, "requestIds": [login, me] })))
        .await;
    assert_eq!(report["iterations"], 2, "{report}");
    assert_eq!(report["summary"]["passed"], 4, "{report}");
    assert_eq!(report["results"][3]["iteration"], 1);

    // A failing assert, stopOnFailure, then JUnit.
    let (status, _) = ctx
        .call(
            Method::PUT,
            &format!("{base}/requests/{login}"),
            &ctx.owner,
            Some(json!({ "spec": { "method": "POST", "url": "{{baseUrl}}/login", "asserts": [{ "expr": "res.status", "op": "eq", "value": "201", "enabled": true }] } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, report) = ctx.call(Method::POST, &format!("{base}/run"), &ctx.owner, Some(json!({ "stopOnFailure": true, "iterations": 3 }))).await;
    assert_eq!(report["summary"]["requests"], 1, "{report}");
    assert_eq!(report["summary"]["failed"], 1);
    assert_eq!(report["results"][0]["asserts"][0], json!({ "name": "res.status eq 201", "passed": false, "error": "attendu 201, obtenu 200" }));
    let (status, headers, xml) = ctx.raw(Method::POST, &format!("{base}/run?format=junit"), &ctx.owner, Some(json!({ "folderId": folder }))).await;
    assert_eq!(status, StatusCode::OK, "{xml}");
    assert!(headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("application/xml"));
    assert!(xml.contains("<testsuites name=\"Shop &amp; co\""), "{xml}");
    assert!(xml.contains("failures=\"1\""), "{xml}");
    assert_eq!(xml.matches("<testsuite ").count(), 2);

    let (status, _) = ctx.call(Method::POST, &format!("{base}/run"), &ctx.owner, Some(json!({ "iterations": 0 }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ctx.call(Method::POST, &format!("{base}/run"), &ctx.owner, Some(json!({ "datasetId": "nope" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An integration token (CI) runs as its owner; a reader's run skips what changes something.
    let owner_id = ctx.owner_id.clone();
    let (_, token) = ctx
        .state
        .db
        .call(move |c| dblumi_base::api_tokens::create(c, &owner_id, "CI", &["api".to_string()], None))
        .await
        .unwrap();
    let (status, report) = ctx.call(Method::POST, &format!("{base}/run"), &token, Some(json!({ "folderId": folder }))).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["summary"]["requests"], 2);

    let (reader_id, reader) = add_user(&ctx.state, "reader@example.com", "user").await;
    let cid = id.clone();
    ctx.state
        .db
        .call(move |c| {
            c.execute("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Readers', 'custom', '', '')", &[])?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![reader_id])?;
            c.execute("INSERT INTO data_permissions (id, group_id, connection_id, access, updated_at) VALUES ('d1', 'g1', ?, 'read', '')", params![cid])?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, report) = ctx.call(Method::POST, &format!("{base}/run"), &reader, Some(json!({ "folderId": folder }))).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["summary"]["skipped"], 1, "{report}");
    assert_eq!(report["results"][1]["skipped"], "Lecture seule : seules les requêtes GET, HEAD et OPTIONS sont permises.");
}
