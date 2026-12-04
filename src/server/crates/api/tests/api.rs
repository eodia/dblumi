//! End-to-end tests of `/api/v1/api-collections`, sending to a local server.

use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    extract::Request as AxumRequest,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Redirect},
    routing::{any, get},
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
    let (_, owner) = add_user(&state, "owner@example.com", "admin").await;
    Ctx { app, state, owner }
}

impl Ctx {
    async fn call(&self, method: Method, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let body = body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty);
        let res = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn collection(&self, base_url: &str) -> String {
        let (status, res) = self
            .call(Method::POST, "/api/v1/connections", &self.owner, Some(json!({ "name": "API", "driver": "http", "host": base_url })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        res["connection"]["id"].as_str().unwrap().to_string()
    }
}

/// A local HTTP server: `/echo` answers what it received.
async fn target() -> String {
    async fn echo(req: AxumRequest) -> impl IntoResponse {
        let method = req.method().to_string();
        let uri = req.uri().to_string();
        let headers: serde_json::Map<String, Value> =
            req.headers().iter().map(|(n, v)| (n.to_string(), Value::from(v.to_str().unwrap_or("")))).collect();
        let body = req.into_body().collect().await.unwrap().to_bytes();
        axum::Json(json!({ "method": method, "uri": uri, "headers": headers, "body": String::from_utf8_lossy(&body) }))
    }
    async fn png() -> impl IntoResponse {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, "image/png".parse().unwrap());
        (h, Bytes::from_static(&[0x89, b'P', b'N', b'G']))
    }
    async fn slow() -> &'static str {
        tokio::time::sleep(Duration::from_secs(3)).await;
        "late"
    }
    let app = Router::new()
        .route("/echo", any(echo))
        .route("/png", get(png))
        .route("/slow", get(slow))
        .route("/redirect", get(|| async { Redirect::temporary("/echo") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn collections_are_listed_apart_and_validated() {
    let ctx = setup().await;
    let id = ctx.collection("https://api.example.com").await;
    let (_, db) = ctx
        .call(Method::POST, "/api/v1/connections", &ctx.owner, Some(json!({ "name": "Db", "driver": "sqlite", "filePath": ":memory:" })))
        .await;
    let ids = |v: &Value| v["connections"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();

    let (_, all) = ctx.call(Method::GET, "/api/v1/connections", &ctx.owner, None).await;
    assert!(!ids(&all).contains(&id));
    let (_, http) = ctx.call(Method::GET, "/api/v1/connections?kind=http", &ctx.owner, None).await;
    assert_eq!(ids(&http), vec![id.clone()]);
    assert_eq!(http["connections"][0]["host"], "https://api.example.com");
    assert_eq!(http["connections"][0]["driver"], "http");
    let (_, both) = ctx.call(Method::GET, "/api/v1/connections?kind=all", &ctx.owner, None).await;
    assert!(ids(&both).contains(&id));
    if let Some(db_id) = db["connection"]["id"].as_str() {
        assert!(ids(&both).contains(&db_id.to_string()) && !ids(&http).contains(&db_id.to_string()));
    }

    let (status, _) = ctx
        .call(Method::POST, "/api/v1/connections", &ctx.owner, Some(json!({ "name": "Bad", "driver": "http", "host": "ftp://x" })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // No base URL at all, then one cleared with "".
    let (status, res) = ctx.call(Method::POST, "/api/v1/connections", &ctx.owner, Some(json!({ "name": "Bare", "driver": "http" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let (status, res) = ctx.call(Method::PUT, &format!("/api/v1/connections/{id}"), &ctx.owner, Some(json!({ "host": "" }))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["connection"]["host"], Value::Null);

    // A database endpoint on a collection fails cleanly.
    let (_, res) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/test"), &ctx.owner, None).await;
    assert!(res.to_string().contains("n'est pas une base de données"), "{res}");
    // Not a collection: 404.
    if let Some(db_id) = db["connection"]["id"].as_str() {
        let (status, _) = ctx.call(Method::GET, &format!("/api/v1/api-collections/{db_id}"), &ctx.owner, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn folders_requests_and_environments() {
    let ctx = setup().await;
    let id = ctx.collection("").await;
    let base = format!("/api/v1/api-collections/{id}");

    let (status, res) = ctx.call(Method::GET, &base, &ctx.owner, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["access"], "write");
    assert_eq!(res["collection"]["baseUrl"], Value::Null);
    assert_eq!(res["collection"]["spec"]["auth"]["type"], "none");

    let (status, res) = ctx.call(Method::POST, &format!("{base}/folders"), &ctx.owner, Some(json!({ "name": "  " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(res["title"], "Le nom est requis.");
    let (status, a) = ctx.call(Method::POST, &format!("{base}/folders"), &ctx.owner, Some(json!({ "name": "A" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    let a = a["folder"]["id"].as_str().unwrap().to_string();
    let (_, b) = ctx.call(Method::POST, &format!("{base}/folders"), &ctx.owner, Some(json!({ "name": "B", "parentId": a }))).await;
    let b = b["folder"]["id"].as_str().unwrap().to_string();
    let (status, res) = ctx.call(Method::PUT, &format!("{base}/folders/{a}"), &ctx.owner, Some(json!({ "parentId": b }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(res["title"], "Un dossier ne peut pas être rangé dans lui-même.");
    let (status, res) = ctx.call(Method::PUT, &format!("{base}/folders/{b}"), &ctx.owner, Some(json!({ "name": "B2", "sortOrder": 5 }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["folder"]["name"], "B2");
    assert_eq!(res["folder"]["parentId"], a.as_str());
    assert_eq!(res["folder"]["spec"]["auth"]["type"], "inherit");

    let (status, req) = ctx
        .call(Method::POST, &format!("{base}/requests"), &ctx.owner, Some(json!({ "name": "List", "folderId": b, "spec": { "method": "post", "url": "/x" } })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{req}");
    assert_eq!(req["request"]["method"], "POST");
    assert_eq!(req["request"]["spec"]["auth"]["type"], "inherit");
    let rid = req["request"]["id"].as_str().unwrap().to_string();
    let (_, res) = ctx
        .call(Method::PUT, &format!("{base}/requests/{rid}"), &ctx.owner, Some(json!({ "spec": { "method": "GET", "url": "/y" }, "folderId": null })))
        .await;
    assert_eq!(res["request"]["url"], "/y");
    assert_eq!(res["request"]["folderId"], Value::Null);
    let (_, res) = ctx.call(Method::PUT, &format!("{base}/requests/{rid}"), &ctx.owner, Some(json!({ "folderId": b }))).await;
    assert_eq!(res["request"]["folderId"], b.as_str());

    // Secrets: encrypted, masked, kept on `null`.
    let (status, env) = ctx
        .call(
            Method::POST,
            &format!("{base}/environments"),
            &ctx.owner,
            Some(json!({ "name": "Prod", "variables": [{ "name": "token", "value": "t0ps3cret", "secret": true }, { "name": "host", "value": "h" }] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(env["environment"]["variables"][0], json!({ "name": "token", "value": "", "secret": true, "enabled": true, "hasValue": true }));
    let eid = env["environment"]["id"].as_str().unwrap().to_string();
    let stored: String = {
        let e = eid.clone();
        ctx.state
            .db
            .call(move |c| c.query_opt("SELECT variables FROM api_environments WHERE id = ?", params![e], |s| s.read::<String, _>(0)))
            .await
            .unwrap()
            .unwrap()
    };
    assert!(!stored.contains("t0ps3cret") && stored.contains("enc:"));
    let (_, env) = ctx
        .call(
            Method::PUT,
            &format!("{base}/environments/{eid}"),
            &ctx.owner,
            Some(json!({ "name": "Production", "variables": [{ "name": "token", "value": null, "secret": true }] })),
        )
        .await;
    assert_eq!(env["environment"]["name"], "Production");
    assert_eq!(env["environment"]["variables"][0]["hasValue"], true);

    let (_, res) = ctx.call(Method::GET, &base, &ctx.owner, None).await;
    assert_eq!(res["folders"].as_array().unwrap().len(), 2);
    assert_eq!(res["requests"].as_array().unwrap().len(), 1);
    assert!(!res.to_string().contains("enc:"));

    // Deleting A takes B and its request.
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/folders/{a}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, res) = ctx.call(Method::GET, &base, &ctx.owner, None).await;
    assert!(res["folders"].as_array().unwrap().is_empty());
    assert!(res["requests"].as_array().unwrap().is_empty());
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/environments/{eid}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/environments/{eid}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn send_resolves_variables_and_masks_secrets() {
    let ctx = setup().await;
    let server = target().await;
    let id = ctx.collection(&server).await;
    let base = format!("/api/v1/api-collections/{id}");

    let (status, res) = ctx
        .call(
            Method::PUT,
            &format!("{base}/spec"),
            &ctx.owner,
            Some(json!({ "spec": {
                "headers": [{ "name": "X-Collection", "value": "col" }, { "name": "X-Level", "value": "col" }],
                "auth": { "type": "bearer", "token": "{{token}}" },
                "vars": [{ "name": "token", "value": "s3cr3t-token", "secret": true }, { "name": "who", "value": "collection" }],
            } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["spec"]["vars"][0]["value"], "");
    let (_, folder) = ctx
        .call(
            Method::POST,
            &format!("{base}/folders"),
            &ctx.owner,
            Some(json!({ "name": "F", "spec": { "headers": [{ "name": "x-level", "value": "folder" }], "vars": [{ "name": "who", "value": "folder" }] } })),
        )
        .await;
    let fid = folder["folder"]["id"].as_str().unwrap().to_string();
    let (_, env) = ctx
        .call(Method::POST, &format!("{base}/environments"), &ctx.owner, Some(json!({ "name": "E", "variables": [{ "name": "n", "value": "42" }] })))
        .await;
    let eid = env["environment"]["id"].as_str().unwrap().to_string();

    let (status, res) = ctx
        .call(
            Method::POST,
            &format!("{base}/send"),
            &ctx.owner,
            Some(json!({
                "spec": {
                    "method": "POST",
                    "url": "{{baseUrl}}/echo?n={{n}}",
                    "params": [{ "name": "t", "value": "{{token}}" }],
                    "body": { "mode": "json", "content": "{\"who\":\"{{who}}\",\"rt\":\"{{rt}}\"}" },
                },
                "folderId": fid,
                "environmentId": eid,
                "runtimeVars": { "rt": "runtime" },
                "name": "Echo",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["status"], 200, "{res}");
    assert_eq!(res["statusText"], "OK");
    let echoed: Value = serde_json::from_str(res["body"].as_str().unwrap()).unwrap();
    assert_eq!(echoed["method"], "POST");
    assert_eq!(echoed["uri"], "/echo?n=42&t=s3cr3t-token");
    assert_eq!(echoed["headers"]["authorization"], "Bearer s3cr3t-token");
    assert_eq!(echoed["headers"]["x-collection"], "col");
    assert_eq!(echoed["headers"]["x-level"], "folder");
    assert_eq!(echoed["headers"]["user-agent"], "dblumi");
    assert_eq!(echoed["headers"]["content-type"], "application/json");
    assert_eq!(echoed["body"], "{\"who\":\"folder\",\"rt\":\"runtime\"}");
    // The echo of the request hides the secret.
    let sent = res["request"].to_string();
    assert!(!sent.contains("s3cr3t-token"), "{sent}");
    assert!(res["request"]["url"].as_str().unwrap().ends_with("t=••••••"));
    assert!(res["contentType"].as_str().unwrap().starts_with("application/json"));
    assert!(res["sizeBytes"].as_u64().unwrap() > 0);

    // Binary bodies come back in base64.
    let (_, res) = ctx.call(Method::POST, &format!("{base}/send"), &ctx.owner, Some(json!({ "spec": { "url": "{{baseUrl}}/png" } }))).await;
    assert_eq!(res["bodyBase64"], "iVBORw==");
    // Redirects are followed unless disabled.
    let (_, res) = ctx.call(Method::POST, &format!("{base}/send"), &ctx.owner, Some(json!({ "spec": { "url": "{{baseUrl}}/redirect" } }))).await;
    assert_eq!(res["status"], 200);
    let (_, res) = ctx
        .call(Method::POST, &format!("{base}/send"), &ctx.owner, Some(json!({ "spec": { "url": "{{baseUrl}}/redirect", "settings": { "followRedirects": false } } })))
        .await;
    assert_eq!(res["status"], 307);
    // Timeouts and unreachable hosts are reported, not thrown.
    let (status, res) = ctx
        .call(Method::POST, &format!("{base}/send"), &ctx.owner, Some(json!({ "spec": { "url": "{{baseUrl}}/slow", "settings": { "timeoutMs": 200 } } })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["error"], "Délai dépassé (200 ms).");
    assert_eq!(res["status"], Value::Null);

    // History: own entries, newest first, URL masked.
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history?limit=2"), &ctx.owner, None).await;
    let h = h["history"].as_array().unwrap().clone();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0]["error"], "Délai dépassé (200 ms).");
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history"), &ctx.owner, None).await;
    let h = h["history"].as_array().unwrap();
    assert_eq!(h.len(), 5);
    let first = h.last().unwrap();
    assert_eq!(first["name"], "Echo");
    assert_eq!(first["method"], "POST");
    assert_eq!(first["status"], 200);
    assert!(!first["url"].as_str().unwrap().contains("s3cr3t"));
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/history"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history"), &ctx.owner, None).await;
    assert!(h["history"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn reading_access_sends_only_safe_methods() {
    let ctx = setup().await;
    let server = target().await;
    let id = ctx.collection(&server).await;
    let base = format!("/api/v1/api-collections/{id}");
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

    let (status, res) = ctx.call(Method::GET, &base, &reader, None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["access"], "read");
    let (_, list) = ctx.call(Method::GET, "/api/v1/connections?kind=http", &reader, None).await;
    assert_eq!(list["connections"].as_array().unwrap().len(), 1);

    let (status, res) = ctx.call(Method::POST, &format!("{base}/send"), &reader, Some(json!({ "spec": { "method": "GET", "url": "{{baseUrl}}/echo" } }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["status"], 200);
    let (status, res) = ctx.call(Method::POST, &format!("{base}/send"), &reader, Some(json!({ "spec": { "method": "DELETE", "url": "{{baseUrl}}/echo" } }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(res["title"], "Lecture seule : seules les requêtes GET, HEAD et OPTIONS sont permises.");
    let (status, _) = ctx.call(Method::POST, &format!("{base}/folders"), &reader, Some(json!({ "name": "X" }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = ctx.call(Method::PUT, &format!("{base}/spec"), &reader, Some(json!({ "spec": {} }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Each sees only their own history.
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history"), &reader, None).await;
    assert_eq!(h["history"].as_array().unwrap().len(), 1);
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history"), &ctx.owner, None).await;
    assert!(h["history"].as_array().unwrap().is_empty());

    let (status, res) = ctx.call(Method::GET, &base, &stranger, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(res["title"], "Collection introuvable.");
    let (status, _) = ctx.call(Method::POST, &format!("{base}/send"), &stranger, Some(json!({ "spec": { "url": "{{baseUrl}}/echo" } }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn import_then_duplicate() {
    let ctx = setup().await;
    let id = ctx.collection("https://api.example.com").await;
    let base = format!("/api/v1/api-collections/{id}");
    let (status, res) = ctx
        .call(
            Method::POST,
            &format!("{base}/import"),
            &ctx.owner,
            Some(json!({
                "spec": { "vars": [{ "name": "key", "value": "imported-secret", "secret": true }] },
                "folders": [{ "ref": "child", "parentRef": "root", "name": "Child" }, { "ref": "root", "name": "Root" }],
                "requests": [{ "name": "One", "folderRef": "child", "spec": { "url": "{{baseUrl}}/1" } }, { "name": "", "spec": {} }],
                "environments": [{ "name": "Dev", "variables": [{ "name": "a", "value": "1" }] }],
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res, json!({ "folders": 2, "requests": 2, "environments": 1 }));
    let (_, data) = ctx.call(Method::GET, &base, &ctx.owner, None).await;
    let folders = data["folders"].as_array().unwrap();
    let root = folders.iter().find(|f| f["name"] == "Root").unwrap();
    let child = folders.iter().find(|f| f["name"] == "Child").unwrap();
    assert_eq!(child["parentId"], root["id"]);
    let one = data["requests"].as_array().unwrap().iter().find(|r| r["name"] == "One").unwrap();
    assert_eq!(one["folderId"], child["id"]);
    assert_eq!(data["collection"]["spec"]["vars"][0]["hasValue"], true);

    let (status, dup) = ctx.call(Method::POST, &format!("/api/v1/connections/{id}/duplicate"), &ctx.owner, Some(json!({ "name": "Copy" }))).await;
    assert!(status.is_success(), "{dup}");
    let copy = dup["connection"]["id"].as_str().unwrap();
    let (_, copied) = ctx.call(Method::GET, &format!("/api/v1/api-collections/{copy}"), &ctx.owner, None).await;
    assert_eq!(copied["collection"]["baseUrl"], "https://api.example.com");
    assert_eq!(copied["folders"].as_array().unwrap().len(), 2);
    assert_eq!(copied["requests"].as_array().unwrap().len(), 2);
    assert_eq!(copied["environments"].as_array().unwrap().len(), 1);
    assert_eq!(copied["collection"]["spec"]["vars"][0]["hasValue"], true);
    let c_root = copied["folders"].as_array().unwrap().iter().find(|f| f["name"] == "Root").unwrap().clone();
    let c_child = copied["folders"].as_array().unwrap().iter().find(|f| f["name"] == "Child").unwrap().clone();
    assert_ne!(c_root["id"], root["id"]);
    assert_eq!(c_child["parentId"], c_root["id"]);
    let c_one = copied["requests"].as_array().unwrap().iter().find(|r| r["name"] == "One").unwrap();
    assert_eq!(c_one["folderId"], c_child["id"]);

    // AI off: the copilot's message.
    let (status, res) = ctx.call(Method::POST, &format!("{base}/generate"), &ctx.owner, Some(json!({ "prompt": "list users" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    assert!(res["title"].as_str().unwrap().contains("n'est pas configuré"), "{res}");
}
