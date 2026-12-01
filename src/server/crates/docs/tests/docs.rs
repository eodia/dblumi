use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use dblumi_base::{config::Config, db::Db, AppState};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

fn app() -> Router {
    let db = Db::open_test();
    dblumi_docs::routes().with_state(AppState::new(Config::for_tests(), db))
}

async fn get(uri: &str) -> (StatusCode, Option<String>, String) {
    let res = app().oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let ct = res.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string());
    let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    (status, ct, body)
}

#[tokio::test]
async fn serves_the_openapi_document_without_auth() {
    let (status, ct, body) = get("/api/docs/openapi.json").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("application/json"));
    assert_eq!(body, dblumi_docs::OPENAPI_JSON);
    assert!(!body.contains('\n') && !body.contains('\r'));

    let spec: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(spec["openapi"], "3.0.3");
    assert_eq!(spec["info"]["version"], "1.0.0");
    assert_eq!(spec["servers"][0]["url"], "/");
    assert!(spec["paths"]["/api/v1/auth/login"]["post"].is_object());
    assert_eq!(spec["components"]["securitySchemes"]["bearerAuth"]["scheme"], "bearer");
}

#[tokio::test]
async fn serves_the_swagger_ui_page() {
    let (status, ct, body) = get("/api/docs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("text/html; charset=UTF-8"));
    assert!(!body.contains('\r'));
    assert!(body.contains("https://cdn.jsdelivr.net/npm/swagger-ui-dist/swagger-ui-bundle.js"));
    assert!(body.contains("dom_id: '#swagger-ui',url: '/api/docs/openapi.json',"));
}

#[tokio::test]
async fn trailing_slashes_are_not_routes() {
    assert_eq!(get("/api/docs/").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("/api/docs/openapi.json/").await.0, StatusCode::NOT_FOUND);
}
