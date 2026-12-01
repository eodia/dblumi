//! [`DbDriver`] → the `DRIVER` of its crate.

use dblumi_driver::{DbDriver, Driver};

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
    }
}
