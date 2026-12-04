use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use dblumi_base::{config::Config, db::Db, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

fn app() -> Router {
    let db = Db::open_test();
    dblumi_server::router(AppState::new(Config::for_tests(), db))
}

async fn call(app: &Router, method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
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
    let cookie = res.headers().get(header::SET_COOKIE).map(|v| v.to_str().unwrap().to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json, cookie)
}

async fn register(app: &Router, email: &str) -> (Value, String) {
    let (status, body, cookie) = call(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "name": "Alice", "password": "correct horse" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(cookie.unwrap().starts_with("dblumi_token="));
    (body["user"].clone(), body["token"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn health() {
    let (status, body, _) = call(&app(), Method::GET, "/api/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn register_me_logout() {
    let app = app();
    let (user, token) = register(&app, "Alice@Example.com").await;
    assert_eq!(user["email"], "alice@example.com");
    assert_eq!(user["isAdmin"], true);
    assert!(user.get("role").is_none());
    assert_eq!(user["hasPassword"], true);

    let (_, second) = register(&app, "bob@example.com").await;
    let (_, me, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&second), None).await;
    assert_eq!(me["user"]["isAdmin"], false);
    assert_eq!(me["user"]["rights"], json!(["create_connections"]));
    assert_eq!(me["user"]["groups"], json!([{ "id": "grp-all", "name": "Tous", "kind": "all" }]));

    let (status, body, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": "alice@example.com", "name": "A", "password": "correct horse" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["title"], "Cette adresse email est déjà utilisée.");

    let (status, me, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["id"], user["id"]);

    let (status, body, cookie) = call(&app, Method::POST, "/api/v1/auth/logout", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "success": true }));
    assert!(cookie.unwrap().contains("Max-Age=0"));

    let (status, body, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["title"], "Token has been revoked");
}

#[tokio::test]
async fn login_rejects_a_wrong_password() {
    let app = app();
    register(&app, "alice@example.com").await;
    let (status, body, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": "alice@example.com", "password": "wrong password" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["title"], "Email ou mot de passe incorrect.");

    let (status, _, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": "ALICE@example.com", "password": "correct horse" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn password_change_revokes_older_tokens() {
    let app = app();
    let (_, token) = register(&app, "alice@example.com").await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    let (status, body, _) = call(
        &app,
        Method::PATCH,
        "/api/v1/auth/password",
        Some(&token),
        Some(json!({ "currentPassword": "nope nope", "newPassword": "battery staple" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["title"], "Mot de passe actuel incorrect.");

    let (status, _, _) = call(
        &app,
        Method::PATCH,
        "/api/v1/auth/password",
        Some(&token),
        Some(json!({ "currentPassword": "correct horse", "newPassword": "battery staple" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body, _) = call(&app, Method::GET, "/api/v1/auth/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["title"], "Password has been changed, please log in again");
}

#[tokio::test]
async fn validation_and_malformed_bodies() {
    let app = app();
    let (status, body, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": "not-an-email", "name": "A", "password": "short" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["success"], false);
    assert_eq!(body["error"]["name"], "ZodError");

    let req = Request::post("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn settings() {
    let app = app();
    let (status, body, _) = call(&app, Method::GET, "/api/v1/settings/auth-providers", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["smtpConfigured"], false);

    let (status, _, _) = call(&app, Method::GET, "/api/v1/settings/copilot-info", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (_, token) = register(&app, "alice@example.com").await;
    let (status, body, _) = call(&app, Method::GET, "/api/v1/settings/copilot-info", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("hourlyQuota").is_some(), "{body}");

    let (status, body, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/forgot-password",
        None,
        Some(json!({ "email": "alice@example.com" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["title"], "SMTP is not configured.");
}
