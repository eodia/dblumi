//! # dblumi-engine — connections, pools, the query executor and their routes
//!
//! Port of `lib/connection-manager.ts`, `services/connection.service.ts`,
//! `services/schema.service.ts` (dispatch), `lib/query-executor.ts` (dispatch),
//! `routes/connections.ts` and `routes/query.ts`. The drivers themselves live
//! in the `dblumi-drv-*` crates, behind the traits of `dblumi-driver`.
//!
//! ## For other crates
//!
//! ```ignore
//! let conn = dblumi_engine::resolve(&state, &connection_id, &user.id).await?;   // access check
//! let pool = dblumi_engine::pool_of(&state, &conn).await?;                      // cached pool
//! let result = dblumi_engine::run_sql(pool.as_ref(), "SELECT 1", 100, conn.target()).await?;
//! let schema = dblumi_engine::fetch_schema(&state, &conn).await?;
//! ```
//!
//! Call [`release_all`] on server shutdown.

// Handlers return axum Response as their error type.
#![allow(clippy::result_large_err)]

pub mod activity;
pub mod catalog;
pub mod connections;
pub mod exec;
pub mod guard;
pub mod history;
pub mod looks;
pub mod manager;
pub mod plan;
pub mod query;
pub mod registry;
pub mod structure;
pub mod tunnel;
pub mod zod;

#[cfg(test)]
mod tests;

use axum::{http::StatusCode, response::IntoResponse, response::Response, Json, Router};
use dblumi_base::AppState;
use serde_json::json;

pub use catalog::{
    can_manage_connection, connect_context, get_connection, get_pool_options, list_connections, CatalogError,
    CatalogResult, ConnectionError, ConnectionInput, ConnectionView,
};
pub use dblumi_driver;
pub use exec::{
    error_message, fetch_schema, get_pool, live_database_of, pool_of, prepare, release, release_all, resolve, resolve_in, run_batch, statement_pool,
    run_sql, run_statement, ResolvedConnection,
};
pub use manager::{manager, ConnectionManager};
pub use query::{sse_event, sse_response, SseSender};
pub use registry::driver_for;

/// Driver names in the order of `DB_DRIVERS` (zod enum messages).
pub const DRIVER_NAMES: [&str; 10] =
    ["postgresql", "mysql", "oracle", "sqlite", "trino", "mongodb", "mssql", "snowflake", "redis", "http"];

/// `/api/v1/connections/...`, `/api/v1/query/...` and `/api/v1/history/...`.
pub fn routes() -> Router<AppState> {
    Router::new().merge(connections::routes()).merge(activity::routes()).merge(query::routes()).merge(history::routes()).merge(looks::routes()).merge(plan::route::routes()).merge(structure::routes())
}

/// The Node `problem(status, title)` body (never masked, unlike `ApiError`).
pub fn problem(status: u16, title: &str) -> Response {
    dblumi_base::error::problem(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), title)
}

/// `{ type: 'error', message }` with a status.
pub fn type_error(status: u16, message: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        Json(json!({ "type": "error", "message": message })),
    )
        .into_response()
}
