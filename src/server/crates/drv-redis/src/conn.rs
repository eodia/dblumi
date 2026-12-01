//! The client (`createRedisClient` of lib/redis.ts): options, the connect
//! retry strategy of @redis/client (`reconnectStrategy`), and sending raw
//! commands with Node's error messages.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dblumi_driver::{DriverError, DriverResult, PoolOptions};
use redis::aio::MultiplexedConnection;
use redis::{AsyncConnectionConfig, Client, ConnectionAddr, ConnectionInfo, ProtocolVersion, RedisConnectionInfo};
use tokio::sync::Mutex;

use crate::classify::redis_database_index;
use crate::reply::Reply;

pub const REDIS_DEFAULT_PORT: i64 = 6379;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// `reconnectStrategy`: `retries > 5` gives up.
const MAX_RETRIES: u64 = 5;

/// Where and how to connect, resolved from the pool options.
#[derive(Clone)]
pub(crate) struct ClientConfig {
    pub host: String,
    /// `None`: not a valid TCP port (every attempt fails, like Node).
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub ssl: bool,
    pub database: i64,
}

impl ClientConfig {
    pub fn from_options(opts: &PoolOptions) -> Self {
        let host = opts.host.as_deref().unwrap_or("localhost").trim();
        let port = opts.port.unwrap_or(REDIS_DEFAULT_PORT);
        Self {
            host: if host.is_empty() { "localhost".into() } else { host.to_string() },
            port: u16::try_from(port).ok(),
            username: opts.username.clone().filter(|s| !s.is_empty()),
            password: opts.password.clone().filter(|s| !s.is_empty()),
            ssl: opts.ssl,
            database: redis_database_index(opts.database.as_deref()),
        }
    }

    fn client(&self) -> Option<Client> {
        let port = self.port?;
        let addr = if self.ssl {
            ConnectionAddr::TcpTls { host: self.host.clone(), port, insecure: false, tls_params: None }
        } else {
            ConnectionAddr::Tcp(self.host.clone(), port)
        };
        let redis = RedisConnectionInfo {
            db: self.database,
            username: self.username.clone(),
            password: self.password.clone(),
            // RESP2, like redis-cli (and Node's `RESP: 2`).
            protocol: ProtocolVersion::RESP2,
        };
        Client::open(ConnectionInfo { addr, redis }).ok()
    }
}

/// The message of a failed command, as `err.message` in Node.
pub(crate) fn error_message(e: &redis::RedisError) -> String {
    if e.is_connection_dropped() {
        return "Socket closed unexpectedly".into();
    }
    match (e.code(), e.detail()) {
        (Some(code), Some(detail)) => format!("{code} {detail}"),
        (Some(code), None) => code.to_string(),
        _ => e.to_string(),
    }
}


/// Sends one command and returns its raw reply (`client.sendCommand(args)`):
/// a top-level error reply is an error, nested ones stay in the reply.
pub(crate) async fn send(conn: &mut MultiplexedConnection, args: &[String]) -> Result<Reply, CommandError> {
    let Some(name) = args.first() else {
        return Err(CommandError::Server("ERR empty command".into()));
    };
    let mut cmd = redis::cmd(name);
    for a in &args[1..] {
        cmd.arg(a.as_bytes());
    }
    match conn.send_packed_command(&cmd).await {
        Ok(redis::Value::ServerError(se)) => Err(CommandError::Server(error_message(&se.into()))),
        Ok(v) => Ok(Reply::from_redis(v)),
        Err(e) => {
            let broken = e.is_unrecoverable_error() || e.is_connection_dropped() || e.is_io_error();
            let msg = error_message(&e);
            Err(if broken { CommandError::Broken(msg) } else { CommandError::Server(msg) })
        }
    }
}

/// A failed command: a server error reply, or a connection now unusable.
#[derive(Debug)]
pub(crate) enum CommandError {
    Server(String),
    Broken(String),
}

impl CommandError {
    pub fn message(&self) -> &str {
        match self {
            CommandError::Server(m) | CommandError::Broken(m) => m,
        }
    }
}

impl From<CommandError> for DriverError {
    fn from(e: CommandError) -> Self {
        DriverError::new(e.message().to_string())
    }
}

/// rustls needs a process-wide crypto provider; the redis crate does not pick one.
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

async fn connect_once(cfg: &ClientConfig) -> Result<MultiplexedConnection, String> {
    let client = cfg.client().ok_or_else(|| "invalid port".to_string())?;
    if cfg.ssl {
        install_crypto_provider();
    }
    let config = AsyncConnectionConfig::new().set_connection_timeout(CONNECT_TIMEOUT);
    let mut conn = client
        .get_multiplexed_async_connection_with_config(&config)
        .await
        .map_err(|e| error_message(&e))?;
    // `name: 'dblumi'`: part of the handshake in @redis/client.
    send(&mut conn, &["CLIENT".into(), "SETNAME".into(), "dblumi".into()])
        .await
        .map_err(|e| e.message().to_string())?;
    Ok(conn)
}

/// `client.connect()` with `reconnectStrategy: retries > 5 ? Error('Redis injoignable') : min(retries * 200, 2000)`.
pub(crate) async fn connect(cfg: &ClientConfig) -> DriverResult<MultiplexedConnection> {
    let mut retries: u64 = 0;
    loop {
        match connect_once(cfg).await {
            Ok(conn) => return Ok(conn),
            Err(e) => {
                // The `error` handler of connection-manager.ts (no secrets in `e`).
                log::warn!("redis client error: {e}");
                if retries > MAX_RETRIES {
                    return Err(DriverError::new("Redis injoignable"));
                }
                tokio::time::sleep(Duration::from_millis((retries * 200).min(2000))).await;
                retries += 1;
            }
        }
    }
}

/// The shared connection of a pool. @redis/client reconnects by itself after
/// a drop; here the next command reconnects (same strategy).
pub(crate) struct Shared {
    pub cfg: ClientConfig,
    slot: Mutex<Option<(u64, MultiplexedConnection)>>,
    generation: AtomicU64,
    closed: AtomicBool,
}

impl Shared {
    pub fn new(cfg: ClientConfig, conn: MultiplexedConnection) -> Arc<Self> {
        Arc::new(Self { cfg, slot: Mutex::new(Some((0, conn))), generation: AtomicU64::new(0), closed: AtomicBool::new(false) })
    }

    fn ensure_open(&self) -> DriverResult<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(DriverError::new("The client is closed"));
        }
        Ok(())
    }

    /// A handle on the shared connection (clones are multiplexed on it).
    pub async fn handle(self: &Arc<Self>) -> DriverResult<Handle> {
        self.ensure_open()?;
        let mut slot = self.slot.lock().await;
        if let Some((gen, conn)) = slot.as_ref() {
            return Ok(Handle { shared: Some(self.clone()), gen: *gen, conn: conn.clone() });
        }
        let conn = connect(&self.cfg).await?;
        self.ensure_open()?;
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *slot = Some((gen, conn.clone()));
        Ok(Handle { shared: Some(self.clone()), gen, conn })
    }

    /// A connection of its own (`client.duplicate()` + `connect()`).
    pub async fn dedicated(&self) -> DriverResult<Handle> {
        self.ensure_open()?;
        let conn = connect(&self.cfg).await?;
        Ok(Handle { shared: None, gen: 0, conn })
    }

    async fn drop_broken(&self, gen: u64) {
        let mut slot = self.slot.lock().await;
        if slot.as_ref().is_some_and(|(g, _)| *g == gen) {
            *slot = None;
        }
    }

    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // Dropping the last clone ends the connection task.
        self.slot.lock().await.take();
    }
}

/// A connection commands are sent on; cheap to clone (pipelined).
#[derive(Clone)]
pub(crate) struct Handle {
    shared: Option<Arc<Shared>>,
    gen: u64,
    conn: MultiplexedConnection,
}

impl Handle {
    pub async fn send(&self, args: &[String]) -> DriverResult<Reply> {
        if let Some(shared) = &self.shared {
            shared.ensure_open()?;
        }
        let mut conn = self.conn.clone();
        match send(&mut conn, args).await {
            Ok(r) => Ok(r),
            Err(e) => {
                if let (CommandError::Broken(_), Some(shared)) = (&e, &self.shared) {
                    shared.drop_broken(self.gen).await;
                }
                Err(e.into())
            }
        }
    }

    pub async fn cmd(&self, args: &[&str]) -> DriverResult<Reply> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        self.send(&owned).await
    }
}
