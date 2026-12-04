//! Oracle driver: port of the `oracle` branches of `lib/connection-manager.ts`
//! (pool), `lib/query-executor.ts` (`runOracleOn` / `executeOracle` with
//! `autoCommit`, batch in one transaction, `injectOracleLimit`),
//! `services/connection.service.ts` (ping), `services/schema.service.ts`
//! (`getOracleSchema`) and `routes/connections.ts` (function, databases,
//! stats, `dumpOracle`).
//!
//! The implementation needs Oracle Instant Client (OCI, through sibyl) and is
//! only compiled with the `oracle` feature; without it [`DRIVER`] refuses to
//! connect with [`NOT_COMPILED_MESSAGE`].
//!
//! Values are what node-oracledb 6 returns by default: NUMBER as a JS number,
//! DATE / TIMESTAMP as a `Date` (local time zone), TIMESTAMP WITH [LOCAL] TIME
//! ZONE as an absolute `Date`, RAW as a Buffer, intervals as
//! `IntervalYM` / `IntervalDS` objects. Differences: CLOB / NCLOB are read as
//! strings and BLOB as a Buffer (node-oracledb returned `Lob` streams), cursor
//! and object columns are `null`.

pub mod convert;
#[cfg(feature = "oracle")]
mod oracle;
mod structure;

use std::sync::Arc;

use dblumi_driver::{async_trait, ConnectContext, DbDriver, Driver, DriverPool, DriverResult, PoolOptions};
#[cfg(not(feature = "oracle"))]
use dblumi_driver::DriverError;

pub use convert::{connect_string, NOT_COMPILED_MESSAGE};
#[cfg(feature = "oracle")]
pub use oracle::{
    ora_error, OracleConn, OraclePool, QueryOutput, CONNECT_TIMEOUT, IDLE_TIMEOUT, MAX_CONNECTIONS, QUEUE_TIMEOUT,
};

pub struct OracleDriver;

pub static DRIVER: OracleDriver = OracleDriver;

#[async_trait]
impl Driver for OracleDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Oracle
    }

    #[cfg(feature = "oracle")]
    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let pool = OraclePool::new(opts);
        log::info!("Pool created (driver oracle)");
        Ok(Arc::new(pool))
    }

    #[cfg(not(feature = "oracle"))]
    async fn connect(&self, _opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        Err(DriverError::new(NOT_COMPILED_MESSAGE).with_code("NOT_COMPILED"))
    }
}

/// Without the `oracle` feature every connection attempt fails clearly.
#[cfg(all(test, not(feature = "oracle")))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refuses_to_connect_without_the_feature() {
        let opts = PoolOptions::new(DbDriver::Oracle);
        let Err(err) = DRIVER.connect(&opts, &ConnectContext::default()).await else { panic!("connected") };
        assert_eq!(err.message, NOT_COMPILED_MESSAGE);
        assert_eq!(err.code.as_deref(), Some("NOT_COMPILED"));
    }
}