//! Saved queries, their versions and real-time collaboration (Yjs over WebSocket):
//! `routes/saved-queries.ts`, its services and `collab/` of the Node API.

pub mod collab;
pub mod folders;
pub mod routes;
pub mod service;
pub mod validate;

use std::sync::Arc;

use axum::{
    routing::{any, get, patch, put},
    Extension, Router,
};
use dblumi_base::AppState;

pub fn routes() -> Router<AppState> {
    use routes::*;
    Router::new()
        .route("/api/v1/saved-queries", get(list).post(create).fallback(not_found))
        .route(
            "/api/v1/saved-queries/reorder",
            patch(reorder).get(get_reorder).put(update_reorder).delete(delete_reorder).fallback(not_found),
        )
        .route("/api/v1/saved-queries/{id}", get(get_one).put(update).delete(delete).fallback(not_found))
        .route("/api/v1/saved-queries/{id}/shares", get(get_shares).put(put_shares).fallback(not_found))
        .route("/api/v1/saved-queries/{id}/versions", get(versions).fallback(not_found))
        .route("/api/v1/saved-queries/{id}/versions/{version_id}", patch(update_label).fallback(not_found))
        .route("/api/v1/saved-queries/{id}/messages", get(messages).fallback(not_found))
        .route("/api/v1/connection-folders", get(folders::list).post(folders::create).fallback(not_found))
        .route(
            "/api/v1/connection-folders/{id}",
            patch(folders::update).delete(folders::delete).fallback(not_found),
        )
        .route("/api/v1/connection-folders/items/{connection_id}", put(folders::place).fallback(not_found))
        .route("/ws/collab/{query_id}", any(collab::collab_socket))
        .layer(Extension(Arc::new(collab::Hub::default())))
}
