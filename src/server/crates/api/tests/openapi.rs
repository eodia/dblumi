//! `POST /api/v1/api-collections/fetch-spec`, against a local server.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    routing::get,
    Router,
};
use chrono::Utc;
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn setup() -> (Router, String) {
    let state = AppState::new(Config::for_tests(), Db::open_test());
    let app = dblumi_engine::routes().merge(dblumi_api::routes()).with_state(state.clone());
    let id = uuid::Uuid::new_v4().to_string();
    let uid = id.clone();
    state
        .db
        .call(move |c| {
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![uid.as_str(), "u@example.com", "User", "user"])?;
            dblumi_base::decide::grant_legacy_role(c, &uid, "user")
        })
        .await
        .unwrap();
    (app, jwt::sign(&state.config.jwt_secret, &id, "u@example.com", Utc::now()))
}

async fn call(app: &Router, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut req = Request::builder().method(Method::POST).uri("/api/v1/api-collections/fetch-spec").header(header::CONTENT_TYPE, "application/json");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn target() -> String {
    let app = Router::new()
        .route("/openapi.yaml", get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], "openapi: 3.0.0\ninfo:\n  title: Pets\n") }))
        .route("/big", get(|| async { "x".repeat(10 * 1024 * 1024 + 1) }))
        .route("/missing", get(|| async { (StatusCode::NOT_FOUND, "no") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn specs_are_fetched_by_the_server() {
    let (app, token) = setup().await;
    let base = target().await;

    let (status, res) = call(&app, Some(&token), json!({ "url": format!("{base}/openapi.yaml") })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["contentType"], "application/yaml");
    assert!(res["text"].as_str().unwrap().starts_with("openapi: 3.0.0"));

    let (status, _) = call(&app, None, json!({ "url": format!("{base}/openapi.yaml") })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, res) = call(&app, Some(&token), json!({ "url": "file:///etc/passwd" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");

    let (status, res) = call(&app, Some(&token), json!({ "url": format!("{base}/missing") })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    assert!(res["title"].as_str().unwrap().contains("404"), "{res}");

    let (status, res) = call(&app, Some(&token), json!({ "url": format!("{base}/big") })).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{res}");
}
