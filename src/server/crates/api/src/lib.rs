//! The API client ("Bruno-like"): collections of HTTP requests kept in a
//! connection of driver `http`, sent by the server.
//!
//! `/api/v1/api-collections/{id}/...`: the collection settings, its folders,
//! requests and environments, the sending of a request, the sender's history,
//! the import of a whole collection and the AI generation of a request, the
//! datasets and the server-side run of a collection (JSON or JUnit report).
//! `POST /api/v1/api-collections/fetch-spec` fetches an OpenAPI document.
//! Secret variables are stored encrypted and never returned; a user's personal
//! values (always encrypted) override the shared ones for them only.

mod datasets;
pub mod expr;
mod generate;
mod openapi;
pub mod personal;
mod routes;
pub mod run;
pub mod send;
pub mod spec;
mod store;

use axum::Router;
use dblumi_base::AppState;

/// `/api/v1/api-collections/...`.
pub fn routes() -> Router<AppState> {
    routes::router()
}