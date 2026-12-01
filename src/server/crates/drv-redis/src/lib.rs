//! Redis driver (lib/redis.ts, lib/redis-command.ts and the `redis` branches
//! of connection-manager.ts, query-executor.ts, schema.service.ts and the
//! connections/query routes).
//!
//! The editor text is a redis-cli command line: [`Driver::prepare`] parses it
//! ([`command::parse_redis_command`]), refuses what cannot run
//! ([`classify::assert_runnable`]) and judges it
//! ([`classify::detect_redis_guardrail`]) into a [`Statement::Native`]
//! holding a [`RedisCommand`]. Replies are shaped like @redis/client 6 in
//! RESP2 mode hands them to Node ([`reply`]).

use std::any::Any;
use std::sync::Arc;

use dblumi_driver::executor::cap;
use dblumi_driver::{
    async_trait, BatchHooks, BatchOptions, ConnectContext, DbDriver, DbSchema, Driver, DriverError, DriverPool,
    DriverResult, ExecutionResult, Guardrail, PoolOptions, RunOptions, Statement, StatementError,
};
use serde_json::Value;

pub mod classify;
pub mod collate;
pub mod command;
mod conn;
mod exec;
pub mod reply;

pub use classify::{assert_runnable, detect_redis_guardrail, key_group, redis_command_name, redis_database_index};
pub use command::{parse_redis_command, quote_redis_arg};
pub use conn::REDIS_DEFAULT_PORT;

/// A parsed editor command (`Statement::Native` of this driver).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedisCommand {
    pub args: Vec<String>,
}

/// `prepareStatement` for Redis: parse, `assertRunnable`, `detectRedisGuardrail`.
pub fn prepare_command(text: &str) -> Result<(RedisCommand, Guardrail), String> {
    let args = parse_redis_command(text)?;
    assert_runnable(&args)?;
    let guardrail = detect_redis_guardrail(&args);
    Ok((RedisCommand { args }, guardrail))
}

pub struct RedisDriver;

pub static DRIVER: RedisDriver = RedisDriver;

#[async_trait]
impl Driver for RedisDriver {
    fn kind(&self) -> DbDriver {
        DbDriver::Redis
    }

    fn prepare(&self, sql: &str) -> Result<(Statement, Guardrail), StatementError> {
        let (cmd, guardrail) = prepare_command(sql).map_err(StatementError)?;
        Ok((Statement::Native(Arc::new(cmd)), guardrail))
    }

    async fn connect(&self, opts: &PoolOptions, _ctx: &ConnectContext) -> DriverResult<Arc<dyn DriverPool>> {
        let cfg = conn::ClientConfig::from_options(opts);
        let connection = conn::connect(&cfg).await?;
        log::info!("Redis client created");
        Ok(Arc::new(RedisPool { shared: conn::Shared::new(cfg, connection) }))
    }
}

/// The client of one Redis connection.
pub struct RedisPool {
    shared: Arc<conn::Shared>,
}

impl RedisPool {
    /// Arguments of a statement: the parsed command, or editor text parsed now.
    fn args(statement: &Statement) -> DriverResult<Vec<String>> {
        if let Some(cmd) = statement.native::<RedisCommand>() {
            return Ok(cmd.args.clone());
        }
        match statement {
            Statement::Sql(text) => prepare_command(text).map(|(c, _)| c.args).map_err(DriverError::new),
            Statement::Native(_) => Err(DriverError::new("Commande Redis invalide.")),
        }
    }

    /// Database index of the connection (`redisDatabaseIndex(poolOpts.database)`).
    pub fn database_index(&self) -> i64 {
        self.shared.cfg.database
    }
}

#[async_trait]
impl DriverPool for RedisPool {
    fn kind(&self) -> DbDriver {
        DbDriver::Redis
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        exec::ping(&self.shared.handle().await?).await
    }

    async fn run_statement(&self, statement: &Statement, opts: &RunOptions) -> DriverResult<ExecutionResult> {
        let args = Self::args(statement)?;
        let limit = cap(opts.limit).map(u64::from);
        let offset = usize::try_from(opts.offset).unwrap_or(usize::MAX);
        exec::execute(&self.shared, &args, limit, offset, &opts.sort).await
    }

    async fn run_batch(&self, statements: &[Statement], opts: &BatchOptions, hooks: &mut dyn BatchHooks) -> DriverResult<()> {
        let commands = statements.iter().map(Self::args).collect::<DriverResult<Vec<_>>>()?;
        exec::run_batch(&self.shared, &commands, opts.limit, hooks).await
    }

    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        exec::schema(&self.shared.handle().await?).await
    }

    async fn table_count(&self, table: &str, _target: Option<&str>) -> DriverResult<f64> {
        exec::count_pattern(&self.shared.handle().await?, table).await
    }

    async fn list_databases(&self, _target: Option<&str>) -> DriverResult<Vec<String>> {
        exec::list_databases(&self.shared.handle().await?, self.database_index()).await
    }

    async fn stats(&self, _target: Option<&str>) -> DriverResult<Value> {
        exec::stats(&self.shared.handle().await?).await
    }

    async fn dump_table(&self, table: &str, include_data: bool, _target: Option<&str>) -> DriverResult<String> {
        exec::dump_pattern(&self.shared.handle().await?, table, include_data).await
    }

    async fn close(&self) {
        self.shared.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_parses_checks_and_judges() {
        let (st, g) = DRIVER.prepare("SET user:1 \"Ada Lovelace\"").unwrap();
        let cmd = st.native::<RedisCommand>().unwrap();
        assert_eq!(cmd.args, vec!["SET", "user:1", "Ada Lovelace"]);
        assert_eq!(g.level, 1);
        let (_, g) = DRIVER.prepare("GET user:1").unwrap();
        assert_eq!(g.level, 0);
        let (_, g) = DRIVER.prepare("FLUSHALL").unwrap();
        assert_eq!(g.level, 4);
        let err = DRIVER.prepare("SUBSCRIBE news").unwrap_err();
        assert_eq!(err.0, "SUBSCRIBE n'est pas supporté dans l'éditeur : le résultat est un flux continu, pas une réponse.");
        assert!(DRIVER.prepare("GET \"open").is_err());
    }
}
