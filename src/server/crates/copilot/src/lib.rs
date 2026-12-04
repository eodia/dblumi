//! The AI copilot: `POST /api/v1/copilot` (an SSE stream from the configured
//! provider, with the schema of the connection as context) and the AI column
//! mapping of the import wizard (`POST /api/v1/import/map-columns`).

pub mod assist;
pub mod attachments;
pub mod conversations;
mod pdf;
pub mod prompt;
pub mod provider;
mod routes;
pub mod service;

pub use routes::{routes, take_quota};
