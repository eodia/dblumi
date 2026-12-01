//! Session pool of `SnowflakeClient` (snowflake-sdk `createPool` with
//! `{ max: 5, min: 0, idleTimeoutMillis: 60_000 }`): sessions are opened
//! lazily, so a bad configuration or login only fails on first use.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dblumi_driver::{DriverResult, PoolOptions};
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::client::{http_client, Session};
use crate::options::{snowflake_options, SessionConfig};

pub const MAX_SESSIONS: usize = 5;
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

struct Idle {
    key: Option<String>,
    session: Session,
    since: Instant,
}

pub struct SessionPool {
    opts: PoolOptions,
    /// Base URL override (tests).
    endpoint: Option<String>,
    http: reqwest::Client,
    permits: Semaphore,
    idle: Arc<Mutex<Vec<Idle>>>,
    closed: AtomicBool,
}

fn spawn_close(sessions: Vec<Session>) {
    if sessions.is_empty() {
        return;
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            for s in sessions {
                s.close().await;
            }
        });
    }
}

impl SessionPool {
    pub fn new(opts: PoolOptions, endpoint: Option<String>) -> DriverResult<Self> {
        Ok(Self {
            opts,
            endpoint,
            http: http_client()?,
            permits: Semaphore::new(MAX_SESSIONS),
            idle: Arc::new(Mutex::new(Vec::new())),
            closed: AtomicBool::new(false),
        })
    }

    pub fn options(&self) -> &PoolOptions {
        &self.opts
    }

    /// Session settings for a target ("DB" or "DB/SCHEMA"; the stored database when `None`).
    pub fn config(&self, target: Option<&str>) -> DriverResult<SessionConfig> {
        let mut o = snowflake_options(&self.opts, target);
        o.endpoint = self.endpoint.clone();
        o.validate()
    }

    fn key(&self, target: Option<&str>) -> Option<String> {
        target.or(self.opts.database.as_deref()).map(str::to_string)
    }

    fn take_idle(&self, key: &Option<String>) -> Option<Session> {
        let mut idle = self.idle.lock().ok()?;
        let (expired, kept): (Vec<Idle>, Vec<Idle>) = idle.drain(..).partition(|i| i.since.elapsed() >= IDLE_TIMEOUT);
        *idle = kept;
        spawn_close(expired.into_iter().map(|i| i.session).collect());
        let pos = idle.iter().rposition(|i| &i.key == key)?;
        Some(idle.remove(pos).session)
    }

    /// `pool.use(fn)`: a pooled session, given back when the lease drops.
    pub async fn acquire(&self, target: Option<&str>) -> DriverResult<Lease<'_>> {
        let permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| dblumi_driver::DriverError::new("Snowflake pool closed"))?;
        let key = self.key(target);
        let session = match self.take_idle(&key) {
            Some(s) => s,
            None => Session::login(self.http.clone(), &self.config(target)?).await?,
        };
        Ok(Lease { pool: self, key, session: Some(session), _permit: permit })
    }

    /// `client.dedicated(fn)`: a fresh session the caller must close.
    pub async fn dedicated(&self, target: Option<&str>) -> DriverResult<Session> {
        Session::login(self.http.clone(), &self.config(target)?).await
    }

    fn release(&self, key: Option<String>, session: Session) {
        if self.closed.load(Ordering::SeqCst) {
            spawn_close(vec![session]);
            return;
        }
        let Ok(mut idle) = self.idle.lock() else { return };
        idle.push(Idle { key, session, since: Instant::now() });
        if idle.len() > MAX_SESSIONS {
            let oldest = idle.remove(0);
            spawn_close(vec![oldest.session]);
        }
    }

    /// `pool.drain()` + `pool.clear()`: logs out the idle sessions; leased
    /// ones are logged out when given back.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let sessions: Vec<Session> = match self.idle.lock() {
            Ok(mut idle) => idle.drain(..).map(|i| i.session).collect(),
            Err(_) => vec![],
        };
        for s in sessions {
            s.close().await;
        }
    }

    #[cfg(test)]
    pub fn idle_count(&self) -> usize {
        self.idle.lock().map(|i| i.len()).unwrap_or(0)
    }
}

pub struct Lease<'a> {
    pool: &'a SessionPool,
    key: Option<String>,
    session: Option<Session>,
    _permit: SemaphorePermit<'a>,
}

impl std::ops::Deref for Lease<'_> {
    type Target = Session;

    fn deref(&self) -> &Session {
        self.session.as_ref().expect("leased session")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            self.pool.release(self.key.take(), s);
        }
    }
}
