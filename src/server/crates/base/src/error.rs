//! HTTP errors with the Node body: `{ type, title, status }` — the web client
//! reads `title`.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug)]
pub enum ApiError {
    /// A problem document: status and title shown to the user.
    Problem(StatusCode, String),
    /// A request body refused by validation, in the zod-validator shape.
    Invalid(serde_json::Value),
    /// Anything unexpected: logged, answered as a bare 500.
    Internal(String),
}

impl ApiError {
    pub fn new(status: u16, title: impl Into<String>) -> Self {
        Self::Problem(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), title.into())
    }
    pub fn unauthorized(title: impl Into<String>) -> Self {
        Self::new(401, title)
    }
    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::Internal(e.to_string())
    }
}

pub fn problem(status: StatusCode, title: &str) -> Response {
    let code = status.as_u16();
    (
        status,
        Json(json!({ "type": format!("https://dblumi.dev/errors/{code}"), "title": title, "status": code })),
    )
        .into_response()
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Problem(status, title) if status.is_server_error() => {
                log::error!("{} {title}", status.as_u16());
                problem(status, "Internal server error")
            }
            Self::Problem(status, title) => problem(status, &title),
            Self::Invalid(body) => (StatusCode::BAD_REQUEST, Json(body)).into_response(),
            Self::Internal(msg) => {
                log::error!("{msg}");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

impl From<sqlite::Error> for ApiError {
    fn from(e: sqlite::Error) -> Self {
        Self::internal(e)
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
