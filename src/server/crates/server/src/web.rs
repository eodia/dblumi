//! What wraps every response: Hono's `secureHeaders()` defaults, the request
//! log, and the built web app with its SPA fallback.

use std::time::Instant;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use dblumi_base::AppState;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

const SECURE_HEADERS: &[(&str, &str)] = &[
    ("cross-origin-resource-policy", "same-origin"),
    ("cross-origin-opener-policy", "same-origin"),
    ("origin-agent-cluster", "?1"),
    ("referrer-policy", "no-referrer"),
    ("strict-transport-security", "max-age=15552000; includeSubDomains"),
    ("x-content-type-options", "nosniff"),
    ("x-dns-prefetch-control", "off"),
    ("x-download-options", "noopen"),
    ("x-frame-options", "SAMEORIGIN"),
    ("x-permitted-cross-domain-policies", "none"),
    ("x-xss-protection", "0"),
];

pub async fn secure_headers(mut res: Response) -> Response {
    let headers = res.headers_mut();
    for (name, value) in SECURE_HEADERS {
        headers.entry(HeaderName::from_static(name)).or_insert(HeaderValue::from_static(value));
    }
    headers.remove("x-powered-by");
    res
}

pub async fn log_requests(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let start = Instant::now();
    let res = next.run(req).await;
    log::info!("{method} {path} {} {}ms", res.status().as_u16(), start.elapsed().as_millis());
    res
}

/// Anything no route matched: the web app (Node served `index.html` for
/// unknown `/api/...` paths too).
pub async fn fallback(State(state): State<AppState>, req: Request) -> Response {
    serve_web(&state.config.public_dir, req).await
}

/// A file of the web app, else `index.html` for the client router.
pub async fn serve_web(public_dir: &str, req: Request) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return (StatusCode::NOT_FOUND, "404 Not Found").into_response();
    }
    let index = std::path::Path::new(public_dir).join("index.html");
    let service = ServeDir::new(public_dir).fallback(ServeFile::new(index));
    match service.oneshot(req).await {
        Ok(res) => res.map(Body::new),
        Err(e) => match e {},
    }
}
