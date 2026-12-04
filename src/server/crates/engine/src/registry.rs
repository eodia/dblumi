//! [`DbDriver`] → the `DRIVER` of its crate.

use std::sync::Arc;

use dblumi_driver::{
    async_trait, ConnectContext, DbDriver, Driver, DriverError, DriverPool, DriverResult, Guardrail, PoolOptions, Statement,
    StatementError,
};

/// The driver implementation of a kind.
pub fn driver_for(kind: DbDriver) -> &'static dyn Driver {
    match kind {
        DbDriver::Postgresql => &dblumi_drv_postgres::DRIVER,
        DbDriver::Sqlite => &dblumi_drv_sqlite::DRIVER,
        DbDriver::Mysql => &dblumi_drv_mysql::DRIVER,
        DbDriver::Mssql => &dblumi_drv_mssql::DRIVER,
        DbDriver::Oracle => &dblumi_drv_oracle::DRIVER,
        DbDriver::Trino => &dblumi_drv_trino::DRIVER,
        DbDriver::Snowflake => &dblumi_drv_snowflake::DRIVER,
        DbDriver::Mongodb => &dblumi_drv_mongodb::DRIVER,
        DbDriver::Redis => &dblumi_drv_redis::DRIVER,
        DbDriver::Http => &HTTP_DRIVER,
    }
}

/// The error of every database operation on an API collection.
pub const NOT_A_DATABASE: &str = "Une collection d'API n'est pas une base de données.";

/// API collections are connections too, but nothing can run on them as a database.
struct HttpStub;

static HTTP_DRIVER: HttpStub = HttpStub;

#[async_trait]
impl Driver for HttpStub {
    fn kind(&self) -> DbDriver {
        DbDriver::Http
    }

    fn prepare(&self, _sql: &str) -> Result<(Statement, Guardrail), StatementError> {
        Err(StatementError(NOT_A_DATABASE.into()))
    }

    async fn connect(&self, _opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        Err(DriverError::new(NOT_A_DATABASE))
    }
}
