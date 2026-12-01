//! Opening one TDS connection like tedious does: SQL Server Browser lookup for
//! named instances, routing (Azure redirects), and tedious' error messages
//! and codes (`ESOCKET`, `ETIMEOUT`, `ELOGIN`, `EINSTLOOKUP`).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dblumi_driver::DriverError;
use tiberius::error::Error as TdsError;
use tiberius::{AuthMethod, Client, Config, EncryptionLevel};
use tokio::net::{lookup_host, TcpStream, UdpSocket};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use crate::config::{MssqlConfig, CONNECT_TIMEOUT};

pub type Conn = Client<Compat<TcpStream>>;

const SQL_SERVER_BROWSER_PORT: u16 = 1434;
/// tedious skips the first three bytes of a browser response.
const MYSTERY_HEADER_LENGTH: usize = 3;

/// Opens and logs in one connection, within the 10 s `connectionTimeout`.
pub async fn connect(cfg: &MssqlConfig) -> Result<Conn, DriverError> {
    let routed: Arc<Mutex<Option<(String, u16)>>> = Arc::new(Mutex::new(None));
    match tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(cfg, routed.clone())).await {
        Ok(r) => r,
        Err(_) => {
            let routing = routed.lock().map(|r| r.clone()).unwrap_or(None);
            Err(DriverError::new(format!(
                "{} in {}ms",
                connect_prefix(cfg, routing.as_ref()),
                CONNECT_TIMEOUT.as_millis()
            ))
            .with_code("ETIMEOUT"))
        }
    }
}

/// `Failed to connect to server:port` (+ ` (redirected from …)` after a routing).
fn connect_prefix(cfg: &MssqlConfig, routing: Option<&(String, u16)>) -> String {
    let postfix = cfg.host_postfix();
    match routing {
        Some((host, port)) => format!("Failed to connect to {host}:{port} (redirected from {}{postfix})", cfg.server),
        None => format!("Failed to connect to {}{postfix}", cfg.server),
    }
}

fn socket_error(cfg: &MssqlConfig, routing: Option<&(String, u16)>, message: &str) -> DriverError {
    DriverError::new(format!("{} - {message}", connect_prefix(cfg, routing))).with_code("ESOCKET")
}

async fn connect_inner(cfg: &MssqlConfig, routed: Arc<Mutex<Option<(String, u16)>>>) -> Result<Conn, DriverError> {
    let port = match (cfg.port, &cfg.instance_name) {
        (Some(p), _) => p,
        (None, Some(instance)) => instance_lookup(&cfg.server, instance)
            .await
            .map_err(|m| DriverError::new(m).with_code("EINSTLOOKUP"))?,
        (None, None) => crate::config::MSSQL_DEFAULT_PORT,
    };
    let mut host = cfg.server.clone();
    let mut port = port;
    let mut routing: Option<(String, u16)> = None;
    loop {
        let tcp = tcp_connect(&host, port).await.map_err(|m| socket_error(cfg, routing.as_ref(), &m))?;
        match Client::connect(tds_config(cfg, &host, port), tcp.compat_write()).await {
            Ok(client) => return Ok(client),
            Err(TdsError::Routing { host: h, port: p }) if routing.is_none() => {
                routing = Some((h.clone(), p));
                if let Ok(mut r) = routed.lock() {
                    *r = routing.clone();
                }
                host = h;
                port = p;
            }
            Err(TdsError::Server(token)) => return Err(DriverError::new(token.message()).with_code("ELOGIN")),
            Err(e) => return Err(socket_error(cfg, routing.as_ref(), &tds_message(&e))),
        }
    }
}

fn tds_config(cfg: &MssqlConfig, host: &str, port: u16) -> Config {
    let mut config = Config::new();
    config.host(host);
    config.port(port);
    if let Some(db) = &cfg.database {
        config.database(db);
    }
    config.application_name("dblumi");
    // encrypt: false still encrypts the login packet, like tedious.
    config.encryption(if cfg.encrypt { EncryptionLevel::Required } else { EncryptionLevel::Off });
    // trustServerCertificate: true.
    config.trust_cert();
    config.authentication(AuthMethod::sql_server(
        cfg.user.as_deref().unwrap_or(""),
        cfg.password.as_deref().unwrap_or(""),
    ));
    config
}

/// The message of a tiberius error without its "An error occured…" prefix.
pub fn tds_message(e: &TdsError) -> String {
    match e {
        TdsError::Io { message, .. } => message.clone(),
        TdsError::Tls(m) => m.clone(),
        TdsError::Server(t) => t.message().to_string(),
        other => other.to_string(),
    }
}

/// tedious `connectInSequence`: every resolved address in turn.
async fn tcp_connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = lookup_host((host, port))
        .await
        .map_err(|_| format!("getaddrinfo ENOTFOUND {host}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("getaddrinfo ENOTFOUND {host}"));
    }
    for addr in addrs {
        if let Ok(stream) = TcpStream::connect(addr).await {
            let _ = stream.set_nodelay(true);
            return Ok(stream);
        }
    }
    Err("Could not connect (sequence)".into())
}

/// tedious `instanceLookup`: asks the SQL Server Browser (UDP 1434) for the
/// TCP port of a named instance.
async fn instance_lookup(server: &str, instance: &str) -> Result<u16, String> {
    let addrs: Vec<SocketAddr> = lookup_host((server, SQL_SERVER_BROWSER_PORT))
        .await
        .map_err(|_| format!("getaddrinfo ENOTFOUND {server}"))?
        .collect();
    let addr = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| format!("getaddrinfo ENOTFOUND {server}"))?;
    let bind: SocketAddr = if addr.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
    let socket = UdpSocket::bind(bind).await.map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 65_535];
    let mut response = None;
    // 1 + 3 retries; the caller's 10 s connect timeout bounds the whole lookup.
    for _ in 0..4 {
        socket.send_to(&[0x02], addr).await.map_err(|e| e.to_string())?;
        if let Ok(Ok((n, _))) = tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buf)).await {
            response = Some(buf[..n].to_vec());
            break;
        }
    }
    let response = response.ok_or_else(|| format!("Failed to get response from SQL Server Browser on {server}"))?;
    let message: String = response.iter().skip(MYSTERY_HEADER_LENGTH).map(|b| (*b & 0x7f) as char).collect();
    parse_browser_response(&message, instance).ok_or_else(|| format!("Port for {instance} not found in {server}"))
}

/// tedious `parseBrowserResponse`: `;;`-separated instances of `name;value` pairs.
pub fn parse_browser_response(response: &str, instance: &str) -> Option<u16> {
    let mut get_port = false;
    for entry in response.split(";;") {
        let parts: Vec<&str> = entry.split(';').collect();
        let mut p = 0;
        while p < parts.len() {
            let name = parts[p];
            let value = parts.get(p + 1).copied().unwrap_or("");
            if name == "tcp" && get_port {
                // parseInt: leading digits; tedious returns NaN (→ "not found") otherwise.
                let digits: String = value.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
                return digits.parse::<u16>().ok().filter(|p| *p != 0);
            }
            if name == "InstanceName" {
                get_port = value.to_uppercase() == instance.to_uppercase();
            }
            p += 2;
        }
    }
    None
}

/// A request error (`RequestError`, code `EREQUEST`) or a lost connection.
pub fn request_error(e: &TdsError) -> DriverError {
    match e {
        TdsError::Server(t) => DriverError::new(t.message()).with_code("EREQUEST"),
        TdsError::Io { message, .. } => DriverError::new(format!("Connection lost - {message}")).with_code("ESOCKET"),
        other => DriverError::new(tds_message(other)).with_code("EREQUEST"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_response() {
        let r = "ServerName;SRV;InstanceName;MSSQLSERVER;IsClustered;No;Version;15.0;tcp;1433;;\
                 ServerName;SRV;InstanceName;SQLEXPRESS;IsClustered;No;Version;15.0;tcp;50123;;";
        assert_eq!(parse_browser_response(r, "sqlexpress"), Some(50123));
        assert_eq!(parse_browser_response(r, "MSSQLSERVER"), Some(1433));
        assert_eq!(parse_browser_response(r, "OTHER"), None);
    }

    #[test]
    fn connect_messages() {
        let cfg = MssqlConfig {
            server: "db".into(),
            port: Some(1433),
            instance_name: None,
            database: None,
            user: None,
            password: None,
            encrypt: false,
        };
        let e = socket_error(&cfg, None, "Could not connect (sequence)");
        assert_eq!(e.message, "Failed to connect to db:1433 - Could not connect (sequence)");
        assert_eq!(e.code.as_deref(), Some("ESOCKET"));
        let routed = ("node2".to_string(), 11000);
        assert_eq!(
            connect_prefix(&cfg, Some(&routed)),
            "Failed to connect to node2:11000 (redirected from db:1433)"
        );
    }

    #[tokio::test]
    async fn refused_connection_is_esocket() {
        // Port 1 on localhost is closed on any sane machine.
        let cfg = MssqlConfig {
            server: "127.0.0.1".into(),
            port: Some(1),
            instance_name: None,
            database: None,
            user: None,
            password: None,
            encrypt: false,
        };
        let Err(e) = connect(&cfg).await else { panic!("port 1 accepted a TDS connection") };
        assert_eq!(e.code.as_deref(), Some("ESOCKET"));
        assert_eq!(e.message, "Failed to connect to 127.0.0.1:1 - Could not connect (sequence)");
    }
}
