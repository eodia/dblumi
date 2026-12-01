//! Port of `lib/connection-manager.ts`: one pool/client per connection id,
//! created on first use (concurrent first uses share one creation), released
//! when the connection changes or is deleted, all closed on shutdown.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use dblumi_driver::{ConnectContext, DbDriver, DriverError, DriverPool, DriverResult, PoolOptions};
use tokio::sync::OnceCell;

use crate::registry::driver_for;

type PoolResult = Result<Arc<dyn DriverPool>, DriverError>;

struct Entry {
    pool: Arc<dyn DriverPool>,
    driver: DbDriver,
    /// `opts.database` of the live client (Trino, MongoDB, Snowflake).
    database: Option<String>,
}

/// A creation in flight, awaited by every concurrent caller.
struct Pending {
    cell: OnceCell<PoolResult>,
    /// Set by the first caller that registers (or discards) the result.
    settled: AtomicBool,
}

#[derive(Default)]
struct Inner {
    pools: HashMap<String, Entry>,
    pending: HashMap<String, Arc<Pending>>,
}

/// The pools of every connection in use. Use [`manager()`] for the process-wide one.
#[derive(Default)]
pub struct ConnectionManager {
    inner: Mutex<Inner>,
}

static MANAGER: LazyLock<ConnectionManager> = LazyLock::new(ConnectionManager::default);

/// The process-wide connection manager (`connectionManager` singleton).
pub fn manager() -> &'static ConnectionManager {
    &MANAGER
}

fn records_database(driver: DbDriver) -> bool {
    matches!(driver, DbDriver::Trino | DbDriver::Mongodb | DbDriver::Snowflake)
}

impl ConnectionManager {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The pool of connection `id`, created from `opts` when there is none.
    /// A creation failure is returned to every caller waiting for it and
    /// nothing is cached (the next call retries).
    pub async fn get_pool(&self, id: &str, opts: &PoolOptions, ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pending = {
            let mut inner = self.lock();
            if let Some(entry) = inner.pools.get(id) {
                return Ok(entry.pool.clone());
            }
            inner
                .pending
                .entry(id.to_string())
                .or_insert_with(|| Arc::new(Pending { cell: OnceCell::new(), settled: AtomicBool::new(false) }))
                .clone()
        };

        let result = pending
            .cell
            .get_or_init(|| async {
                let driver = driver_for(opts.driver);
                driver.connect(opts, ctx).await
            })
            .await
            .clone();

        if !pending.settled.swap(true, Ordering::SeqCst) {
            let mut inner = self.lock();
            let current = inner.pending.get(id).is_some_and(|p| Arc::ptr_eq(p, &pending));
            if current {
                inner.pending.remove(id);
                if let Ok(pool) = &result {
                    let database = if records_database(opts.driver) {
                        opts.database.clone().filter(|d| !d.is_empty())
                    } else {
                        None
                    };
                    inner.pools.insert(id.to_string(), Entry { pool: pool.clone(), driver: opts.driver, database });
                }
            } else if let Ok(pool) = &result {
                // Released while being created (credentials changed, database
                // switched): never register a pool built from stale options.
                spawn_close(id.to_string(), pool.clone());
            }
        }
        result
    }

    /// Forgets the pool immediately and closes it in the background (closing
    /// may wait for running queries).
    pub fn release(&self, id: &str) {
        let entry = {
            let mut inner = self.lock();
            inner.pending.remove(id);
            inner.pools.remove(id)
        };
        if let Some(entry) = entry {
            spawn_close(id.to_string(), entry.pool);
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.lock().pools.contains_key(id)
    }

    /// Target of the LIVE client for Trino, Snowflake and MongoDB (set by
    /// switch-database, never persisted); `None` for the other drivers.
    pub fn live_database(&self, id: &str) -> Option<String> {
        let inner = self.lock();
        let entry = inner.pools.get(id)?;
        if records_database(entry.driver) {
            entry.database.clone()
        } else {
            None
        }
    }

    /// Closes every pool (server shutdown).
    pub async fn release_all(&self) {
        let entries: Vec<(String, Entry)> = {
            let mut inner = self.lock();
            inner.pending.clear();
            inner.pools.drain().collect()
        };
        futures_util::future::join_all(entries.into_iter().map(|(id, e)| close(id, e.pool))).await;
    }
}

async fn close(id: String, pool: Arc<dyn DriverPool>) {
    pool.close().await;
    log::info!("Connection pool released (connectionId {id})");
}

fn spawn_close(id: String, pool: Arc<dyn DriverPool>) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(close(id, pool));
        }
        Err(_) => drop(pool),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_driver::{async_trait, DbSchema, Driver, ExecutionResult, RunOptions, Statement};
    use std::any::Any;

    #[tokio::test]
    async fn concurrent_first_uses_share_one_pool() {
        let dir = crate::tests::scratch_dir("manager");
        let file = dir.join("a.db").to_string_lossy().to_string();
        let mut opts = PoolOptions::new(DbDriver::Sqlite);
        opts.file_path = Some(file);
        let ctx = ConnectContext { database_path: dir.join("dblumi.db").to_string_lossy().to_string(), sqlite_allowed_dir: None };
        let m = ConnectionManager::default();
        let (a, b) = tokio::join!(m.get_pool("c1", &opts, &ctx), m.get_pool("c1", &opts, &ctx));
        assert!(Arc::ptr_eq(&a.unwrap(), &b.unwrap()));
        assert!(m.has("c1"));
        m.release("c1");
        assert!(!m.has("c1"));
        let c = m.get_pool("c1", &opts, &ctx).await.unwrap();
        assert!(m.has("c1"));
        m.release_all().await;
        assert!(!m.has("c1"));
        drop(c);
        crate::tests::remove_scratch_dir(&dir).await;
    }

    #[tokio::test]
    async fn failures_are_not_cached() {
        // The catalog itself is a forbidden path: connect fails before opening anything.
        let mut opts = PoolOptions::new(DbDriver::Sqlite);
        opts.file_path = Some("dblumi-internal.db".into());
        let m = ConnectionManager::default();
        let ctx = ConnectContext { database_path: "dblumi-internal.db".into(), sqlite_allowed_dir: None };
        assert!(m.get_pool("x", &opts, &ctx).await.is_err());
        assert!(!m.has("x"));
    }

    struct Fake;
    #[async_trait]
    impl DriverPool for Fake {
        fn kind(&self) -> DbDriver {
            DbDriver::Trino
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        async fn ping(&self, _: Option<&str>) -> DriverResult<()> {
            Ok(())
        }
        async fn run_statement(&self, _: &Statement, _: &RunOptions) -> DriverResult<ExecutionResult> {
            Ok(ExecutionResult::default())
        }
        async fn schema(&self, _: Option<&str>) -> DriverResult<DbSchema> {
            Ok(DbSchema::default())
        }
        async fn close(&self) {}
    }

    #[test]
    fn live_database_only_for_per_client_targets() {
        let m = ConnectionManager::default();
        m.lock().pools.insert(
            "t".into(),
            Entry { pool: Arc::new(Fake), driver: DbDriver::Trino, database: Some("hive/sales".into()) },
        );
        m.lock().pools.insert(
            "p".into(),
            Entry { pool: Arc::new(Fake), driver: DbDriver::Postgresql, database: Some("db".into()) },
        );
        assert_eq!(m.live_database("t").as_deref(), Some("hive/sales"));
        assert_eq!(m.live_database("p"), None);
        assert_eq!(m.live_database("none"), None);
        let _ = <dblumi_drv_sqlite::SqliteDriver as Driver>::kind(&dblumi_drv_sqlite::DRIVER);
    }
}
