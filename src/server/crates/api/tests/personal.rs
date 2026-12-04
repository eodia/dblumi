//! End-to-end tests of the personal variable values (`{BASE}/personal-vars`):
//! encrypted at rest, per user, overriding the shared values when sending and
//! running, masked like secrets, removed with their environment, user or collection.

use axum::{
    body::Body,
    extract::Request as AxumRequest,
    http::{header, Method, Request, StatusCode},
    response::IntoResponse,
    routing::any,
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

    async fn count(&self, sql: &'static str, arg: String) -> i64 {
        self.state.db.call(move |c| c.query_opt(sql, params![arg], |s| s.read::<i64, _>(0))).await.unwrap().unwrap_or(0)
    }
}

/// `/echo` answers the received URI and headers.
async fn target() -> String {
    async fn echo(req: AxumRequest) -> impl IntoResponse {
        let uri = req.uri().to_string();
        let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        axum::Json(json!({ "uri": uri, "auth": auth }))
    }
    let app = Router::new().route("/echo", any(echo));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn personal_values_are_encrypted_per_user_and_masked() {
    let state = AppState::new(Config::for_tests(), Db::open_test());
    let app = dblumi_engine::routes().merge(dblumi_api::routes()).with_state(state.clone());
    let (_, owner) = add_user(&state, "owner@example.com", "admin").await;
    let ctx = Ctx { app, state, owner };
    let server = target().await;

    let (status, res) = ctx
        .call(Method::POST, "/api/v1/connections", &ctx.owner, Some(json!({ "name": "API", "driver": "http", "host": server })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let id = res["connection"]["id"].as_str().unwrap().to_string();
    let base = format!("/api/v1/api-collections/{id}");

    // `token`: a secret everyone sets for themselves; `key`: a shared environment value.
    let (status, res) = ctx
        .call(Method::PUT, &format!("{base}/spec"), &ctx.owner, Some(json!({ "spec": { "vars": [{ "name": "token", "value": "", "secret": true }] } })))
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (_, env) = ctx
        .call(Method::POST, &format!("{base}/environments"), &ctx.owner, Some(json!({ "name": "E", "variables": [{ "name": "key", "value": "shared-key" }] })))
        .await;
    let eid = env["environment"]["id"].as_str().unwrap().to_string();

    // A reader may set their own values.
    let (reader_id, reader) = add_user(&ctx.state, "reader@example.com", "user").await;
    let (_, stranger) = add_user(&ctx.state, "stranger@example.com", "user").await;
    let (rid, cid) = (reader_id.clone(), id.clone());
    ctx.state
        .db
        .call(move |c| {
            c.execute("INSERT INTO groups (id, name, kind, created_at, updated_at) VALUES ('g1', 'Readers', 'custom', '', '')", &[])?;
            c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, 'g1')", params![rid])?;
            c.execute("INSERT INTO data_permissions (id, group_id, connection_id, access, updated_at) VALUES ('d1', 'g1', ?, 'read', '')", params![cid])?;
            Ok(())
        })
        .await
        .unwrap();
    let pv = format!("{base}/personal-vars");
    let (status, res) = ctx.call(Method::PUT, &pv, &reader, Some(json!({ "environmentId": null, "name": "token", "value": "reader-tok-123" }))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, res) = ctx.call(Method::PUT, &pv, &reader, Some(json!({ "environmentId": eid, "name": "key", "value": "reader-key-456" }))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, list) = ctx.call(Method::GET, &pv, &reader, None).await;
    assert_eq!(status, StatusCode::OK);
    let list = list["personalVars"].as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["environmentId"], Value::Null);
    assert_eq!(list[0]["name"], "token");
    assert_eq!(list[0]["hasValue"], true);
    assert_eq!(list[1]["environmentId"], eid.as_str());
    assert!(list.iter().all(|p| p.get("value").is_none()));
    assert!(!Value::Array(list).to_string().contains("reader-"));

    // Encrypted at rest.
    let raw: Vec<String> = {
        let r = reader_id.clone();
        ctx.state
            .db
            .call(move |c| c.query_all("SELECT value_enc FROM api_personal_vars WHERE user_id = ?", params![r], |s| s.read::<String, _>(0)))
            .await
            .unwrap()
    };
    assert_eq!(raw.len(), 2);
    assert!(raw.iter().all(|v| v.starts_with("enc:") && !v.contains("reader-")));

    // Bad input; a stranger does not see the collection.
    let (status, _) = ctx.call(Method::PUT, &pv, &reader, Some(json!({ "environmentId": "nope", "name": "key", "value": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::PUT, &pv, &reader, Some(json!({ "name": " ", "value": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = ctx.call(Method::PUT, &pv, &stranger, Some(json!({ "name": "token", "value": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ctx.call(Method::GET, &pv, &stranger, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The reader's send uses their values, masked in the echo and the history.
    let send = json!({
        "spec": { "method": "GET", "url": "{{baseUrl}}/echo?k={{key}}", "auth": { "type": "bearer", "token": "{{token}}" } },
        "environmentId": eid,
    });
    let (status, res) = ctx.call(Method::POST, &format!("{base}/send"), &reader, Some(send.clone())).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let echoed: Value = serde_json::from_str(res["body"].as_str().unwrap()).unwrap();
    assert_eq!(echoed["auth"], "Bearer reader-tok-123");
    assert_eq!(echoed["uri"], "/echo?k=reader-key-456");
    let sent = res["request"].to_string();
    assert!(!sent.contains("reader-tok-123") && !sent.contains("reader-key-456"), "{sent}");
    let (_, h) = ctx.call(Method::GET, &format!("{base}/history"), &reader, None).await;
    assert!(!h.to_string().contains("reader-key-456"), "{h}");

    // Not the owner's: the shared values apply to them.
    let (_, res) = ctx.call(Method::POST, &format!("{base}/send"), &ctx.owner, Some(send.clone())).await;
    let echoed: Value = serde_json::from_str(res["body"].as_str().unwrap()).unwrap();
    assert!(!echoed["auth"].as_str().unwrap().contains("reader"), "{echoed}");
    assert_eq!(echoed["uri"], "/echo?k=shared-key");
    let (_, list) = ctx.call(Method::GET, &pv, &ctx.owner, None).await;
    assert_eq!(list["personalVars"], json!([]));

    // The server-side run uses them too.
    let (_, req) = ctx
        .call(
            Method::POST,
            &format!("{base}/requests"),
            &ctx.owner,
            Some(json!({ "name": "Echo", "spec": {
                "method": "GET", "url": "{{baseUrl}}/echo",
                "auth": { "type": "bearer", "token": "{{token}}" },
                "asserts": [{ "expr": "res.body.auth", "op": "eq", "value": "Bearer reader-tok-123", "enabled": true }],
            } })),
        )
        .await;
    assert!(req["request"]["id"].is_string(), "{req}");
    let (status, report) = ctx.call(Method::POST, &format!("{base}/run"), &reader, Some(json!({ "environmentId": eid }))).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["summary"]["passed"], 1, "{report}");
    assert!(!report.to_string().contains("reader-key-456"), "{report}");

    // An empty value deletes; deleting the environment removes its values.
    let (_, res) = ctx.call(Method::PUT, &pv, &reader, Some(json!({ "name": "token", "value": "" }))).await;
    assert_eq!(res["personalVars"].as_array().unwrap().len(), 1, "{res}");
    let (status, _) = ctx.call(Method::DELETE, &format!("{base}/environments/{eid}"), &ctx.owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(ctx.count("SELECT count(*) FROM api_personal_vars WHERE collection_id = ?", id.clone()).await, 0);

    // Deleting the user, then the collection, removes theirs.
    ctx.call(Method::PUT, &pv, &reader, Some(json!({ "name": "token", "value": "again" }))).await;
    let (_, other) = add_user(&ctx.state, "other@example.com", "admin").await;
    ctx.call(Method::PUT, &pv, &other, Some(json!({ "name": "token", "value": "other-tok" }))).await;
    assert_eq!(ctx.count("SELECT count(*) FROM api_personal_vars WHERE collection_id = ?", id.clone()).await, 2);
    let r = reader_id.clone();
    ctx.state.db.call(move |c| c.execute("DELETE FROM users WHERE id = ?", params![r])).await.unwrap();
    assert_eq!(ctx.count("SELECT count(*) FROM api_personal_vars WHERE user_id = ?", reader_id).await, 0);
    let (status, _) = ctx.call(Method::DELETE, &format!("/api/v1/connections/{id}"), &ctx.owner, None).await;
    assert!(status.is_success(), "{status}");
    assert_eq!(ctx.count("SELECT count(*) FROM api_personal_vars WHERE collection_id = ?", id).await, 0);
}
