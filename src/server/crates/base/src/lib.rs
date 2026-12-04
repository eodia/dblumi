//! The foundation shared by every dblumi crate: configuration, the SQLite
//! catalog and its migrations, secrets (AES-GCM, JWT, argon2), authentication,
//! HTTP errors and mail — each one compatible with the Node API it replaces.

pub mod ai;
pub mod api_tokens;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod db;
pub mod decide;
pub mod error;
pub mod jwt;
pub mod mailer;
pub mod password;
pub mod time;
pub mod validate;

use std::sync::Arc;

pub use config::Config;
pub use db::Db;
pub use error::ApiError;

/// What every handler receives.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Db,
}

impl AppState {
    pub fn new(config: Config, db: Db) -> Self {
        Self { config: Arc::new(config), db }
    }
}
