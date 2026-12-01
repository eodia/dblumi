//! The `mssql` ConnectionPool equivalent: at most 5 connections, idle ones
//! closed after 30 s, 30 s to get a slot (tarn's `acquireTimeoutMillis`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use dblumi_driver::{DriverError, DriverResult};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::config::{MssqlConfig, ACQUIRE_TIMEOUT, IDLE_TIMEOUT, MAX_CONNECTIONS};
use crate::conn::{connect, Conn};

struct Idle {
    conn: Conn,
    since: Instant,
}

pub(crate) struct Inner {
    pub(crate) config: MssqlConfig,
    idle: Mutex<Vec<Idle>>,
    slots: Arc<Semaphore>,
    closed: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct Pool {
    pub(crate) inner: Arc<Inner>,
}

const CLOSED: &str = "Connection is closed.";

impl Pool {
    pub fn new(config: MssqlConfig) -> Self {
        let inner = Arc::new(Inner {
            config,
            idle: Mutex::new(Vec::new()),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            closed: AtomicBool::new(false),
        });
        spawn_reaper(Arc::downgrade(&inner));
        Self { inner }
    }

    /// An idle connection, or a new one when none is idle.
    pub async fn acquire(&self) -> DriverResult<Pooled> {
        let inner = &self.inner;
        if inner.closed.load(Ordering::SeqCst) {
            return Err(DriverError::new(CLOSED).with_code("ECONNCLOSED"));
        }
        let permit = tokio::time::timeout(ACQUIRE_TIMEOUT, inner.slots.clone().acquire_owned())
            .await
            .map_err(|_| DriverError::new("operation timed out for an unknown reason"))?
            .map_err(|_| DriverError::new(CLOSED).with_code("ECONNCLOSED"))?;
        let reused = {
            let mut idle = inner.idle.lock().map_err(|_| DriverError::new(CLOSED))?;
            let mut found = None;
            while let Some(entry) = idle.pop() {
                if entry.since.elapsed() < IDLE_TIMEOUT {
                    found = Some(entry.conn);
                    break;
                }
            }
            found
        };
        let conn = match reused {
            Some(c) => c,
            None => connect(&inner.config).await?,
        };
        Ok(Pooled { conn: Some(conn), _permit: Some(permit), pool: inner.clone() })
    }

    /// Gives a connection to the pool without a borrower (the eager first
    /// connection of `pool.connect()`).
    pub fn put_idle(&self, conn: Conn) {
        if let Ok(mut idle) = self.inner.idle.lock() {
            idle.push(Idle { conn, since: Instant::now() });
        }
    }

    /// `pool.close()`: idle connections now, busy ones when released.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        if let Ok(mut idle) = self.inner.idle.lock() {
            idle.clear();
        }
        self.inner.slots.close();
    }

    pub fn idle_count(&self) -> usize {
        self.inner.idle.lock().map(|i| i.len()).unwrap_or(0)
    }
}

fn spawn_reaper(inner: Weak<Inner>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(inner) = inner.upgrade() else { return };
            if inner.closed.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut idle) = inner.idle.lock() {
                idle.retain(|e| e.since.elapsed() < IDLE_TIMEOUT);
            };
        }
    });
}

/// A connection checked out of the pool. Dropping it without
/// [`Pooled::release`]`(false)` closes the connection.
pub(crate) struct Pooled {
    conn: Option<Conn>,
    _permit: Option<OwnedSemaphorePermit>,
    pool: Arc<Inner>,
}

impl Pooled {
    pub fn conn(&mut self) -> &mut Conn {
        // Present until released: `release` consumes self.
        self.conn.as_mut().expect("connection present until released")
    }

    /// Back to the pool, or closed when `discard` (after an error, a
    /// session-changing statement or an unfinished result).
    pub fn release(mut self, discard: bool) {
        if let Some(conn) = self.conn.take() {
            if !discard && !self.pool.closed.load(Ordering::SeqCst) {
                if let Ok(mut idle) = self.pool.idle.lock() {
                    idle.push(Idle { conn, since: Instant::now() });
                }
            }
        }
    }
}
