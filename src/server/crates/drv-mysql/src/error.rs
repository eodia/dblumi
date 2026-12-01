//! mysql2-shaped errors: the server message with `err.code` set to the
//! symbolic errno name (`ER_NO_SUCH_TABLE`…), Node network errors otherwise.

use std::io::ErrorKind;

use dblumi_driver::DriverError;
use mysql_async::{Error, IoError};

#[path = "error_names.rs"]
mod names;

/// `ErrorCodeToName[errno]`.
pub fn error_name(errno: u16) -> Option<&'static str> {
    names::ERROR_NAMES.binary_search_by_key(&errno, |(n, _)| *n).ok().map(|i| names::ERROR_NAMES[i].1)
}

/// Whether the connection that produced `e` can no longer be used.
pub fn is_fatal(e: &Error) -> bool {
    !matches!(e, Error::Server(_))
}

pub fn mysql_error(e: &Error, host: &str, port: u16) -> DriverError {
    match e {
        Error::Server(s) => {
            let err = DriverError::new(s.message.clone());
            match error_name(s.code) {
                Some(name) => err.with_code(name),
                None => err,
            }
        }
        Error::Io(IoError::Io(io)) => io_error(io, host, port),
        Error::Io(IoError::Tls(t)) => DriverError::new(t.to_string()),
        other => DriverError::new(other.to_string()),
    }
}

pub fn io_error(io: &std::io::Error, host: &str, port: u16) -> DriverError {
    match io.kind() {
        ErrorKind::ConnectionRefused => {
            DriverError::new(format!("connect ECONNREFUSED {host}:{port}")).with_code("ECONNREFUSED")
        }
        ErrorKind::TimedOut => timeout_error(),
        ErrorKind::ConnectionReset => DriverError::new("read ECONNRESET").with_code("ECONNRESET"),
        ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe | ErrorKind::ConnectionAborted => {
            DriverError::new("Connection lost: The server closed the connection.").with_code("PROTOCOL_CONNECTION_LOST")
        }
        _ => {
            let text = io.to_string().to_lowercase();
            if text.contains("lookup") || text.contains("no such host") || text.contains("name or service not known") {
                return DriverError::new(format!("getaddrinfo ENOTFOUND {host}")).with_code("ENOTFOUND");
            }
            DriverError::new(io.to_string())
        }
    }
}

/// mysql2's `connectTimeout` error.
pub fn timeout_error() -> DriverError {
    DriverError::new("connect ETIMEDOUT").with_code("ETIMEDOUT")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_errnos_like_mysql2() {
        assert_eq!(error_name(1146), Some("ER_NO_SUCH_TABLE"));
        assert_eq!(error_name(1064), Some("ER_PARSE_ERROR"));
        assert_eq!(error_name(1045), Some("ER_ACCESS_DENIED_ERROR"));
        assert_eq!(error_name(1), Some("EE_CANTCREATEFILE"));
        assert_eq!(error_name(65000), None);
        let refused = std::io::Error::from(ErrorKind::ConnectionRefused);
        let e = io_error(&refused, "db", 3306);
        assert_eq!((e.message.as_str(), e.code.as_deref()), ("connect ECONNREFUSED db:3306", Some("ECONNREFUSED")));
    }
}
