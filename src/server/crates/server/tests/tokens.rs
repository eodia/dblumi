use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use dblumi_base::{config::Config, db::Db, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

fn app() -> (Router, Db) {
    let db = Db::open_test();
    (dblumi_server::router(AppState::new(Config::for_tests(), db.clone())), db)
}

async fn call(app: &Router, method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let req = match body {
        Some(body) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn register(app: &Router, email: &str) -> String {
    let (status, body) = call(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "name": "Alice", "password": "correct horse" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn create(app: &Router, jwt: &str, body: Value) -> (String, String) {
    let (status, created) = call(app, Method::POST, "/api/v1/me/tokens", Some(jwt), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    (created["id"].as_str().unwrap().to_string(), created["token"].as_str().unwrap().to_string())
}

async fn mcp_ping(app: &Router, token: &str) -> StatusCode {
    call(app, Method::POST, "/mcp", Some(token), Some(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))).await.0
}

#[tokio::test]
async fn create_list_use_and_revoke() {
    let (app, _) = app();
    let jwt = register(&app, "alice@example.com").await;

    let (id, token) = create(&app, &jwt, json!({ "name": "CI", "surfaces": ["mcp", "api"], "expiresDays": 30 })).await;
    assert!(token.starts_with("dbl_"));

    let (status, body) = call(&app, Method::GET, "/api/v1/me/tokens", Some(&jwt), None).await;
    assert_eq!(status, StatusCode::OK);
    let tokens = body["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["id"], id.as_str());
    assert_eq!(tokens[0]["name"], "CI");
    assert_eq!(tokens[0]["surfaces"], json!(["api", "mcp"]));
    assert_eq!(tokens[0]["prefix"], &token[..12]);
    assert!(tokens[0]["expiresAt"].is_string());
    assert!(tokens[0]["lastUsedAt"].is_null());
    assert!(!body.to_string().contains(&token), "the secret is never listed");

    // The token authenticates REST calls as its owner, with their rights.
    let (status, me) = call(&app, Method::GET, "/api/v1/auth/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["user"]["email"], "alice@example.com");
    assert_eq!(me["user"]["isAdmin"], true);
    let (_, body) = call(&app, Method::GET, "/api/v1/me/tokens", Some(&jwt), None).await;
    assert!(body["tokens"][0]["lastUsedAt"].is_string());
    assert_eq!(mcp_ping(&app, &token).await, StatusCode::OK);

    // A token creates and revokes no token.
    let (status, _) = call(&app, Method::POST, "/api/v1/me/tokens", Some(&token), Some(json!({ "name": "x", "surfaces": ["api"] }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&app, Method::DELETE, &format!("/api/v1/me/tokens/{id}"), Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Another user neither sees nor revokes it.
    let bob = register(&app, "bob@example.com").await;
    let (_, body) = call(&app, Method::GET, "/api/v1/me/tokens", Some(&bob), None).await;
    assert_eq!(body["tokens"], json!([]));
    let (status, _) = call(&app, Method::DELETE, &format!("/api/v1/me/tokens/{id}"), Some(&bob), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = call(&app, Method::DELETE, &format!("/api/v1/me/tokens/{id}"), Some(&jwt), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, Method::GET, "/api/v1/me/tokens", Some(&jwt), None).await;
    assert_eq!(body["tokens"], json!([]));
    let (status, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(mcp_ping(&app, &token).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn validation() {
    let (app, _) = app();
    let jwt = register(&app, "alice@example.com").await;
    for body in [
        json!({ "name": "", "surfaces": ["api"] }),
        json!({ "name": "x", "surfaces": [] }),
        json!({ "name": "x", "surfaces": ["rest"] }),
        json!({ "name": "x", "surfaces": ["api"], "expiresDays": 0 }),
        json!({ "name": "x", "surfaces": ["api"], "expiresDays": 1.5 }),
    ] {
        let (status, res) = call(&app, Method::POST, "/api/v1/me/tokens", Some(&jwt), Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} → {res}");
    }
    create(&app, &jwt, json!({ "name": "x", "surfaces": ["api"], "expiresDays": null })).await;
    let (status, _) = call(&app, Method::GET, "/api/v1/me/tokens", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn surfaces_expiry_and_unknown_tokens() {
    let (app, db) = app();
    let jwt = register(&app, "alice@example.com").await;
    let (_, api_only) = create(&app, &jwt, json!({ "name": "api", "surfaces": ["api"] })).await;
    let (_, mcp_only) = create(&app, &jwt, json!({ "name": "mcp", "surfaces": ["mcp"] })).await;

    let (status, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&api_only), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mcp_ping(&app, &api_only).await, StatusCode::FORBIDDEN);

    let (status, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&mcp_only), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(mcp_ping(&app, &mcp_only).await, StatusCode::OK);

    // A session JWT never reaches the MCP server.
    assert_eq!(mcp_ping(&app, &jwt).await, StatusCode::UNAUTHORIZED);
    assert_eq!(mcp_ping(&app, "dbl_unknown").await, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&app, Method::GET, "/api/v1/auth/me", Some("dbl_unknown"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let hash = dblumi_base::api_tokens::hash(&api_only);
    db.run_blocking(move |c| c.execute("UPDATE api_tokens SET expires_at = ? WHERE token_hash = ?", params!["2000-01-01T00:00:00.000Z", hash]))
        .unwrap();
    let (status, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&api_only), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, body) = call(&app, Method::GET, "/api/v1/me/tokens", Some(&jwt), None).await;
    let expired: Vec<bool> = body["tokens"].as_array().unwrap().iter().map(|t| t["expired"].as_bool().unwrap()).collect();
    assert_eq!(expired.iter().filter(|e| **e).count(), 1);
}
