//! `mssqlConfig` of lib/mssql.ts: connection settings derived from the
//! connection's options.

use std::time::Duration;

use dblumi_driver::PoolOptions;

pub const MSSQL_DEFAULT_PORT: u16 = 1433;
/// `pool: { max: 5 }`.
pub const MAX_CONNECTIONS: usize = 5;
/// `pool: { idleTimeoutMillis: 30_000 }`.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// `connectionTimeout: 10_000`.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(10_000);
/// `requestTimeout: 10 * 60_000` (mssql's default of 15 s is too short for reports).
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(600_000);
/// tarn's default `acquireTimeoutMillis`.
pub const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(30);

/// Settings of every connection of one pool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MssqlConfig {
    pub server: String,
    /// `None` when the host names an instance (`server\SQLEXPRESS`): the port
    /// is then resolved by the SQL Server Browser.
    pub port: Option<u16>,
    pub instance_name: Option<String>,
    pub database: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    /// `options.encrypt: !!opts.ssl` (the certificate is always trusted).
    pub encrypt: bool,
}

impl MssqlConfig {
    /// The host may name an instance (`server\SQLEXPRESS`): the port is then not sent.
    pub fn from_options(opts: &PoolOptions) -> Self {
        let host = opts.host.as_deref().unwrap_or("").trim();
        let mut parts = host.split('\\');
        let server = parts.next().unwrap_or("").to_string();
        let instance_name = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
        let port = if instance_name.is_some() {
            None
        } else {
            // Ports outside u16 cannot be reached anyway; Node would fail at connect.
            Some(opts.port.and_then(|p| u16::try_from(p).ok()).unwrap_or(MSSQL_DEFAULT_PORT))
        };
        let non_empty = |v: &Option<String>| v.clone().filter(|s| !s.is_empty());
        MssqlConfig {
            server,
            port,
            instance_name,
            database: non_empty(&opts.database),
            user: non_empty(&opts.username),
            password: non_empty(&opts.password),
            encrypt: opts.ssl,
        }
    }

    /// tedious' `hostPostfix` in connection error messages: `:1433` or `\INSTANCE`.
    pub fn host_postfix(&self) -> String {
        match (self.port, &self.instance_name) {
            (Some(p), _) => format!(":{p}"),
            (None, Some(i)) => format!("\\{i}"),
            (None, None) => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_driver::DbDriver;

    fn opts(host: &str, port: Option<i64>) -> PoolOptions {
        let mut o = PoolOptions::new(DbDriver::Mssql);
        o.host = Some(host.into());
        o.port = port;
        o.database = Some("app".into());
        o.username = Some("sa".into());
        o.password = Some("secret".into());
        o
    }

    #[test]
    fn host_and_port() {
        let c = MssqlConfig::from_options(&opts("db.local", Some(1444)));
        assert_eq!(c.server, "db.local");
        assert_eq!(c.port, Some(1444));
        assert_eq!(c.instance_name, None);
        assert_eq!(c.database.as_deref(), Some("app"));
        assert_eq!(c.user.as_deref(), Some("sa"));
        assert!(!c.encrypt);
        assert_eq!(MssqlConfig::from_options(&opts("db.local", None)).port, Some(1433));
        assert_eq!(c.host_postfix(), ":1444");
    }

    #[test]
    fn named_instance_has_no_port() {
        let mut o = opts(" srv\\SQLEXPRESS ", Some(1444));
        o.ssl = true;
        let c = MssqlConfig::from_options(&o);
        assert_eq!(c.server, "srv");
        assert_eq!(c.port, None);
        assert_eq!(c.instance_name.as_deref(), Some("SQLEXPRESS"));
        assert!(c.encrypt);
        assert_eq!(c.host_postfix(), "\\SQLEXPRESS");
    }

    #[test]
    fn empty_credentials_are_omitted() {
        let mut o = opts("h", None);
        o.database = Some(String::new());
        o.username = Some(String::new());
        o.password = Some(String::new());
        let c = MssqlConfig::from_options(&o);
        assert_eq!((c.database, c.user, c.password), (None, None, None));
    }
}
