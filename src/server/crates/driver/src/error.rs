//! Driver errors, carrying what the Node routes read from a driver exception:
//! `message`, `code` (SQLSTATE, errno name…) and `detail` (pg).

use std::fmt;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriverError {
    /// `err.message`. May be empty (the routes then fall back to `code`).
    pub message: String,
    /// `err.code`, e.g. a SQLSTATE (`42P01`) or `ECONNREFUSED`.
    pub code: Option<String>,
    /// `err.detail` (PostgreSQL), sent to the editor with the error event.
    pub detail: Option<String>,
}

pub type DriverResult<T> = Result<T, DriverError>;

impl DriverError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), code: None, detail: None }
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Error of an operation a driver does not implement. The engine checks
    /// `DRIVER_SUPPORT` / driver kinds before calling optional operations, so
    /// this only surfaces when a route is reached through a missing port.
    pub fn unsupported(operation: &str, driver: crate::DbDriver) -> Self {
        Self::new(format!("{operation} non supporté par {}.", driver.label())).with_code("UNSUPPORTED")
    }

    /// Error of a driver crate that is still a stub.
    pub fn not_ported(driver: crate::DbDriver) -> Self {
        Self::new(format!("Le driver {} n'est pas encore disponible dans ce serveur.", driver.label()))
            .with_code("NOT_PORTED")
    }

    /// `errorMessage(err, fallback)` of the routes: the message, else
    /// `Database error (<code>)`, else the fallback.
    pub fn message_or(&self, fallback: &str) -> String {
        if !self.message.is_empty() {
            self.message.clone()
        } else if let Some(code) = self.code.as_deref().filter(|c| !c.is_empty()) {
            format!("Database error ({code})")
        } else {
            fallback.to_string()
        }
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message_or("Database error"))
    }
}

impl std::error::Error for DriverError {}

impl From<std::io::Error> for DriverError {
    fn from(e: std::io::Error) -> Self {
        DriverError::new(e.to_string())
    }
}

/// A statement the driver could not parse (mongosh syntax, redis-cli
/// arguments): answered with a 400 before anything runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementError(pub String);

impl fmt::Display for StatementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StatementError {}
