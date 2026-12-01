//! The PostgreSQL catalog behind the same synchronous [`super::Conn`] as
//! SQLite: calls run on a small runtime of their own (the handlers call the
//! catalog from blocking threads), values are converted to and from SQLite's.

use std::{
    cell::RefCell,
    collections::HashMap,
    error::Error,
    future::Future,
    str::FromStr,
    sync::LazyLock,
    time::Duration,
};

use bytes::BytesMut;
use tokio_postgres::{
    config::SslMode,
    types::{to_sql_checked, FromSql, IsNull, ToSql, Type},
    Client, NoTls,
};

use super::{sql_error, tls::RustlsTls, translate::translate, SqlResult, Value};

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("dblumi-catalog")
        .enable_all()
        .build()
        .expect("catalog runtime")
});

/// Runs `f` to completion on the catalog runtime. Not from an async task:
/// from a blocking thread (`spawn_blocking`) or a plain one.
fn block_on<F: Future>(f: F) -> F::Output {
    RUNTIME.block_on(f)
}

fn pg_error(e: tokio_postgres::Error) -> sqlite::Error {
    let message = match e.as_db_error() {
        Some(db) => format!("{} ({})", db.message(), db.code().code()),
        None => match e.source() {
            Some(source) => format!("{e}: {source}"),
            None => e.to_string(),
        },
    };
    sql_error(message)
}

#[derive(Clone)]
enum Tls {
    None,
    Rustls(RustlsTls),
}

/// Where to connect: `DATABASE_URL`, its `sslmode` understood as libpq does.
#[derive(Clone)]
pub struct Target {
    config: tokio_postgres::Config,
    tls: Tls,
    /// `sslmode=prefer`: falls back to a plain connection.
    fallback_plain: bool,
}

impl Target {
    pub fn parse(url: &str, schema: Option<&str>) -> SqlResult<Self> {
        let mut parsed = url::Url::parse(url).map_err(|e| sql_error(format!("DATABASE_URL: {e}")))?;
        let mut sslmode = String::from("prefer");
        let mut rootcert = None;
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter_map(|(k, v)| match k.as_ref() {
                "sslmode" => {
                    sslmode = v.to_lowercase();
                    None
                }
                "sslrootcert" => {
                    rootcert = Some(v.into_owned());
                    None
                }
                _ => Some((k.into_owned(), v.into_owned())),
            })
            .collect();
        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            parsed.query_pairs_mut().clear().extend_pairs(kept);
        }
        let mut config =
            tokio_postgres::Config::from_str(parsed.as_str()).map_err(|e| sql_error(format!("DATABASE_URL: {e}")))?;
        if config.get_connect_timeout().is_none() {
            config.connect_timeout(Duration::from_secs(10));
        }
        config.application_name("dblumi");
        if let Some(schema) = schema {
            config.options(format!("-c search_path={schema}"));
        }
        let tls_error = |e: std::io::Error| sql_error(format!("DATABASE_URL: TLS: {e}"));
        let (mode, tls, fallback_plain) = match sslmode.as_str() {
            "disable" => (SslMode::Disable, Tls::None, false),
            "allow" | "prefer" => (SslMode::Prefer, Tls::Rustls(RustlsTls::unverified().map_err(tls_error)?), true),
            "require" => (SslMode::Require, Tls::Rustls(RustlsTls::unverified().map_err(tls_error)?), false),
            "verify-ca" | "verify-full" => {
                (SslMode::Require, Tls::Rustls(RustlsTls::verified(rootcert.as_deref()).map_err(tls_error)?), false)
            }
            other => return Err(sql_error(format!("DATABASE_URL: unknown sslmode {other}"))),
        };
        config.ssl_mode(mode);
        Ok(Self { config, tls, fallback_plain })
    }

    /// `user@host:port/db`, for the logs.
    pub fn describe(&self) -> String {
        let host = self
            .config
            .get_hosts()
            .first()
            .map(|h| match h {
                tokio_postgres::config::Host::Tcp(h) => h.clone(),
                #[cfg(unix)]
                tokio_postgres::config::Host::Unix(p) => p.display().to_string(),
            })
            .unwrap_or_default();
        let port = self.config.get_ports().first().copied().unwrap_or(5432);
        format!(
            "{}@{host}:{port}/{}",
            self.config.get_user().unwrap_or(""),
            self.config.get_dbname().unwrap_or("")
        )
    }

    fn connect(&self) -> SqlResult<Client> {
        block_on(async {
            match &self.tls {
                Tls::None => {
                    let (client, connection) = self.config.connect(NoTls).await.map_err(pg_error)?;
                    tokio::spawn(async move {
                        if let Err(e) = connection.await {
                            log::warn!("catalog connection: {e}");
                        }
                    });
                    Ok(client)
                }
                Tls::Rustls(tls) => match self.config.connect(tls.clone()).await {
                    Ok((client, connection)) => {
                        tokio::spawn(async move {
                            if let Err(e) = connection.await {
                                log::warn!("catalog connection: {e}");
                            }
                        });
                        Ok(client)
                    }
                    // A server without TLS answers "no" to the TLS request, which
                    // `prefer` accepts; a failing handshake is retried in clear,
                    // as libpq does.
                    Err(e) if self.fallback_plain && e.as_db_error().is_none() => {
                        let mut plain = self.config.clone();
                        plain.ssl_mode(SslMode::Disable);
                        let (client, connection) = plain.connect(NoTls).await.map_err(|_| pg_error(e))?;
                        tokio::spawn(async move {
                            if let Err(e) = connection.await {
                                log::warn!("catalog connection: {e}");
                            }
                        });
                        Ok(client)
                    }
                    Err(e) => Err(pg_error(e)),
                },
            }
        })
    }
}

pub struct PgConn {
    target: Target,
    client: Client,
    /// Prepared statements, by SQLite text.
    statements: RefCell<HashMap<String, tokio_postgres::Statement>>,
}

impl PgConn {
    pub fn connect(target: Target) -> SqlResult<Self> {
        let client = target.connect()?;
        Ok(Self { target, client, statements: RefCell::new(HashMap::new()) })
    }

    /// Reconnects after the server closed the connection (restart, idle timeout…).
    pub fn ensure_open(&mut self) -> SqlResult<()> {
        if self.client.is_closed() {
            log::warn!("catalog connection lost, reconnecting");
            self.client = self.target.connect()?;
            self.statements.get_mut().clear();
        }
        Ok(())
    }

    pub fn batch(&self, sql: &str) -> SqlResult<()> {
        block_on(self.client.batch_execute(sql)).map_err(pg_error)
    }

    fn prepare(&self, sql: &str) -> SqlResult<tokio_postgres::Statement> {
        if let Some(s) = self.statements.borrow().get(sql) {
            return Ok(s.clone());
        }
        let statement = block_on(self.client.prepare(&translate(sql))).map_err(pg_error)?;
        let mut cache = self.statements.borrow_mut();
        // Queries with `IN (?, ?, …)` vary with their lists: keep the cache bounded.
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(sql.to_string(), statement.clone());
        Ok(statement)
    }

    pub fn execute(&self, sql: &str, params: &[Value]) -> SqlResult<usize> {
        let statement = self.prepare(sql)?;
        let params: Vec<Param> = params.iter().map(Param).collect();
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as _).collect();
        block_on(self.client.execute(&statement, &refs)).map(|n| n as usize).map_err(pg_error)
    }

    pub fn query(&self, sql: &str, params: &[Value]) -> SqlResult<Vec<Vec<Value>>> {
        let statement = self.prepare(sql)?;
        let params: Vec<Param> = params.iter().map(Param).collect();
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as _).collect();
        let rows = block_on(self.client.query(&statement, &refs)).map_err(pg_error)?;
        rows.iter()
            .map(|row| (0..row.len()).map(|i| row.try_get::<_, Raw>(i).map(|r| r.0).map_err(pg_error)).collect())
            .collect()
    }
}

/// A SQLite value sent as whatever type PostgreSQL expects for the parameter.
#[derive(Debug)]
struct Param<'a>(&'a Value);

type BoxError = Box<dyn Error + Sync + Send>;

fn is_text(ty: &Type) -> bool {
    matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN)
}

impl ToSql for Param<'_> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, BoxError> {
        let text = |s: &str, out: &mut BytesMut| s.to_sql(&Type::TEXT, out);
        match self.0 {
            Value::Null => Ok(IsNull::Yes),
            Value::Integer(i) => match *ty {
                Type::INT8 => i.to_sql(ty, out),
                Type::INT4 => i32::try_from(*i)?.to_sql(ty, out),
                Type::INT2 => i16::try_from(*i)?.to_sql(ty, out),
                Type::BOOL => (*i != 0).to_sql(ty, out),
                Type::FLOAT8 => (*i as f64).to_sql(ty, out),
                Type::FLOAT4 => (*i as f32).to_sql(ty, out),
                _ if is_text(ty) => text(&i.to_string(), out),
                _ => Err(format!("cannot send an integer as {ty}").into()),
            },
            Value::Float(f) => match *ty {
                Type::FLOAT8 => f.to_sql(ty, out),
                Type::FLOAT4 => (*f as f32).to_sql(ty, out),
                Type::INT8 if f.fract() == 0.0 => (*f as i64).to_sql(ty, out),
                Type::INT4 if f.fract() == 0.0 => (*f as i32).to_sql(ty, out),
                _ if is_text(ty) => text(&f.to_string(), out),
                _ => Err(format!("cannot send a float as {ty}").into()),
            },
            Value::String(s) => match *ty {
                Type::BYTEA => s.as_bytes().to_sql(ty, out),
                Type::INT8 => s.trim().parse::<i64>()?.to_sql(ty, out),
                Type::INT4 => s.trim().parse::<i32>()?.to_sql(ty, out),
                Type::FLOAT8 => s.trim().parse::<f64>()?.to_sql(ty, out),
                _ => text(s, out),
            },
            Value::Binary(b) => match *ty {
                Type::BYTEA => b.as_slice().to_sql(ty, out),
                _ if is_text(ty) => text(std::str::from_utf8(b)?, out),
                _ => Err(format!("cannot send bytes as {ty}").into()),
            },
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// A column read back as a SQLite value.
struct Raw(Value);

impl<'a> FromSql<'a> for Raw {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, BoxError> {
        Ok(Raw(match *ty {
            Type::BOOL => Value::Integer(bool::from_sql(ty, raw)? as i64),
            Type::INT2 => Value::Integer(i16::from_sql(ty, raw)? as i64),
            Type::INT4 => Value::Integer(i32::from_sql(ty, raw)? as i64),
            Type::INT8 => Value::Integer(i64::from_sql(ty, raw)?),
            Type::OID => Value::Integer(u32::from_sql(ty, raw)? as i64),
            Type::FLOAT4 => Value::Float(f32::from_sql(ty, raw)? as f64),
            Type::FLOAT8 => Value::Float(f64::from_sql(ty, raw)?),
            Type::NUMERIC => numeric(raw)?,
            Type::BYTEA => Value::Binary(raw.to_vec()),
            _ => Value::String(String::from_utf8_lossy(raw).into_owned()),
        }))
    }

    fn from_sql_null(_: &Type) -> Result<Self, BoxError> {
        Ok(Raw(Value::Null))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

/// `numeric` (what `sum(bigint)` returns): an integer when it is one, as SQLite.
fn numeric(raw: &[u8]) -> Result<Value, BoxError> {
    let word = |i: usize| -> Result<i16, BoxError> {
        raw.get(i..i + 2).map(|b| i16::from_be_bytes([b[0], b[1]])).ok_or_else(|| "short numeric".into())
    };
    let ndigits = word(0)? as usize;
    let weight = word(2)? as i32;
    let sign = word(4)? as u16;
    let dscale = word(6)?;
    if sign == 0xC000 {
        return Ok(Value::Float(f64::NAN));
    }
    let mut value = 0f64;
    for d in 0..ndigits {
        value += word(8 + 2 * d)? as f64 * 10000f64.powi(weight - d as i32);
    }
    if sign == 0x4000 {
        value = -value;
    }
    if dscale == 0 && value.abs() < 9.0e15 {
        Ok(Value::Integer(value as i64))
    } else {
        Ok(Value::Float(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numerics() {
        // 12345 = [1, 2345] base 10000, weight 1.
        let raw = [0, 2, 0, 1, 0, 0, 0, 0, 0, 1, 0x09, 0x29];
        assert_eq!(numeric(&raw).unwrap(), Value::Integer(12345));
        // -1.5 = [1, 5000], weight 0, dscale 1.
        let raw = [0, 2, 0, 0, 0x40, 0, 0, 1, 0, 1, 0x13, 0x88];
        assert_eq!(numeric(&raw).unwrap(), Value::Float(-1.5));
    }

    #[test]
    fn strips_libpq_only_parameters_from_the_url() {
        let t = Target::parse("postgres://u:secret@db:6543/cat?sslmode=verify-full&sslrootcert=/nope&connect_timeout=3", None);
        // The root certificate is read eagerly: a missing one is an error.
        assert!(t.is_err());
        let t = Target::parse("postgresql://u:secret@db:6543/cat?sslmode=disable&connect_timeout=3", Some("s1")).unwrap();
        assert_eq!(t.describe(), "u@db:6543/cat");
        assert_eq!(t.config.get_connect_timeout(), Some(&Duration::from_secs(3)));
        assert_eq!(t.config.get_options(), Some("-c search_path=s1"));
        assert!(Target::parse("postgres://u@db/cat?sslmode=bogus", None).is_err());
    }
}
