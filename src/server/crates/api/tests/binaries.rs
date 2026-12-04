//! Binary bodies through `/send`: responses in base64 with their file name,
//! raw request bodies (`binary` mode) above axum's default 2 MB limit.

use axum::{
    body::{Body, Bytes},
    extract::Request as AxumRequest,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::IntoResponse,
    routing::{any, get},
    Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::Utc;
use dblumi_base::{config::Config, db::Db, jwt, params, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(app: &Router, token: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn target() -> String {
    async fn zip() -> impl IntoResponse {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, "application/zip".parse().unwrap());
        h.insert(header::CONTENT_DISPOSITION, "attachment; filename=\"a.zip\"; filename*=UTF-8''r%C3%A9sum%C3%A9.zip".parse().unwrap());
        (h, Bytes::from_static(&[b'P', b'K', 3, 4, 0xff, 0]))
    }
    async fn raw() -> impl IntoResponse {
        Bytes::from_static(&[0xff, 0xfe, 0])
    }
    async fn csv() -> impl IntoResponse {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, "text/csv; charset=utf-8".parse().unwrap());
        (h, "a;b\n1;2\n")
    }
    async fn echo(req: AxumRequest) -> impl IntoResponse {
        let ct = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let body = req.into_body().collect().await.unwrap().to_bytes();
        axum::Json(json!({ "contentType": ct, "len": body.len(), "head": body.iter().take(4).copied().collect::<Vec<u8>>() }))
    }
    let app = Router::new().route("/zip", get(zip)).route("/raw", get(raw)).route("/csv", get(csv)).route("/echo", any(echo));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn binary_responses_and_bodies() {
    let state = AppState::new(Config::for_tests(), Db::open_test());
    let app = dblumi_engine::routes().merge(dblumi_api::routes()).with_state(state.clone());
    let uid = uuid::Uuid::new_v4().to_string();
    let u = uid.clone();
    state
        .db
        .call(move |c| {
            c.execute("INSERT INTO users (id, email, name, role) VALUES (?, ?, ?, ?)", params![u.as_str(), "o@example.com", "O", "admin"])?;
            dblumi_base::decide::grant_legacy_role(c, &u, "admin")
        })
        .await
        .unwrap();
    let token = jwt::sign(&state.config.jwt_secret, &uid, "o@example.com", Utc::now());
    let server = target().await;
    let (status, res) = call(&app, &token, "/api/v1/connections", json!({ "name": "API", "driver": "http", "host": server })).await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let send = format!("/api/v1/api-collections/{}/send", res["connection"]["id"].as_str().unwrap());

    let (_, res) = call(&app, &token, &send, json!({ "spec": { "url": "{{baseUrl}}/zip" } })).await;
    assert_eq!(B64.decode(res["bodyBase64"].as_str().unwrap()).unwrap(), [b'P', b'K', 3, 4, 0xff, 0]);
    assert_eq!(res["fileName"], "résumé.zip");
    assert_eq!(res["binary"], true);
    assert!(res.get("body").is_none());
    // No content type and not UTF-8: binary too; CSV stays text.
    let (_, res) = call(&app, &token, &send, json!({ "spec": { "url": "{{baseUrl}}/raw" } })).await;
    assert_eq!(res["bodyBase64"], B64.encode([0xff, 0xfe, 0]));
    let (_, res) = call(&app, &token, &send, json!({ "spec": { "url": "{{baseUrl}}/csv" } })).await;
    assert_eq!(res["body"], "a;b\n1;2\n");
    assert!(res.get("bodyBase64").is_none());

    // A 3 MB file sent raw (above axum's default 2 MB JSON limit).
    let mut file = vec![0u8; 3 * 1024 * 1024];
    file[..4].copy_from_slice(&[0x89, b'P', b'N', b'G']);
    let spec = json!({ "method": "POST", "url": "{{baseUrl}}/echo", "body": { "mode": "binary", "fileName": "x.png", "fileBase64": B64.encode(&file), "contentType": "image/png" } });
    let (status, res) = call(&app, &token, &send, json!({ "spec": spec })).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let echoed: Value = serde_json::from_str(res["body"].as_str().unwrap()).unwrap();
    assert_eq!(echoed["contentType"], "image/png");
    assert_eq!(echoed["len"], file.len());
    assert_eq!(echoed["head"], json!([0x89, b'P', b'N', b'G']));
    assert_eq!(res["request"]["body"], format!("<binaire : {} octets>", file.len()));
}
