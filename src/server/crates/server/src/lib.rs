//! The dblumi HTTP server: every crate's routes, then the built web app with
//! its client-side fallback.

pub mod logger;
pub mod routes;
pub mod web;

use axum::{
    http::{header, HeaderValue, Method},
    middleware,
    routing::{delete, get, patch, post},
    Router,
};
use dblumi_base::AppState;
use tower_http::cors::{AllowHeaders, CorsLayer};

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/health", get(routes::health::health))
        .route("/api/health/", get(routes::health::health))
        .route("/api/v1/auth/register", post(routes::auth::register))
        .route("/api/v1/auth/login", post(routes::auth::login))
        .route("/api/v1/auth/logout", post(routes::auth::logout))
        .route("/api/v1/auth/me", get(routes::auth::me))
        .route("/api/v1/auth/language", patch(routes::auth::language))
        .route("/api/v1/auth/password", patch(routes::auth::password))
        .route("/api/v1/auth/forgot-password", post(routes::auth::forgot_password))
        .route("/api/v1/auth/reset-password", post(routes::auth::reset_password))
        .route("/api/v1/auth/ws-token", get(routes::auth::ws_token))
        .route("/api/v1/me/tokens", get(routes::tokens::list).post(routes::tokens::create))
        .route("/api/v1/me/tokens/{id}", delete(routes::tokens::revoke))
        .route("/api/v1/settings/auth-providers", get(routes::settings::auth_providers))
        .route("/api/v1/settings/copilot-info", get(routes::settings::copilot_info))
        .merge(dblumi_engine::routes())
        .merge(dblumi_admin::routes())
        .merge(dblumi_saved::routes())
        .merge(dblumi_oauth::routes())
        .merge(dblumi_docs::routes())
        .merge(dblumi_copilot::routes())
        .merge(dblumi_transfer::routes())
        .merge(dblumi_dbusers::routes())
        .merge(dblumi_compare::routes())
        .merge(dblumi_tasks::routes())
        .merge(dblumi_api::routes())
        .merge(dblumi_mcp::routes());

    let production = state.config.production;
    let mut app = api
        .fallback(web::fallback)
        .with_state(state)
        .layer(middleware::map_response(web::secure_headers))
        .layer(middleware::from_fn(web::log_requests));

    if !production {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(["http://localhost:5173", "http://localhost:5174"].map(HeaderValue::from_static))
                .allow_credentials(true)
                .allow_methods([Method::GET, Method::HEAD, Method::PUT, Method::POST, Method::DELETE, Method::PATCH])
                .allow_headers(AllowHeaders::mirror_request())
                .expose_headers([header::CONTENT_TYPE]),
        );
    }
    app
}
