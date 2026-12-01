//! A recording pool/session for unit tests of the per-driver flows.

use std::any::Any;
use std::sync::{Arc, Mutex};

use dblumi_engine::dblumi_driver::{
    async_trait, DbDriver, DbSchema, DriverError, DriverPool, DriverResult, ExecutionResult, Row, RunOptions, Session,
    Statement,
};
use serde_json::Value;

#[derive(Default)]
struct Shared {
    log: Vec<(String, Vec<Value>)>,
    closed: Vec<bool>,
    fails: Vec<(String, String)>,
    replies: Vec<(String, Vec<Row>)>,
    sessions: usize,
}

#[derive(Clone)]
pub struct FakePool {
    kind: DbDriver,
    shared: Arc<Mutex<Shared>>,
}

impl FakePool {
    pub fn new(kind: DbDriver) -> Self {
        Self { kind, shared: Default::default() }
    }

    /// Statements starting with `prefix` fail with `message`.
    pub fn fail_on(&self, prefix: &str, message: &str) {
        self.shared.lock().unwrap().fails.push((prefix.into(), message.into()));
    }

    /// Statements containing `needle` return `rows`.
    pub fn reply(&self, needle: &str, rows: Vec<Row>) {
        self.shared.lock().unwrap().replies.push((needle.into(), rows));
    }

    pub fn log(&self) -> Vec<(String, Vec<Value>)> {
        self.shared.lock().unwrap().log.clone()
    }

    pub fn sqls(&self) -> Vec<String> {
        self.log().into_iter().map(|(s, _)| s).collect()
    }

    /// `discard` flag of each closed session.
    pub fn closed(&self) -> Vec<bool> {
        self.shared.lock().unwrap().closed.clone()
    }

    pub fn sessions(&self) -> usize {
        self.shared.lock().unwrap().sessions
    }

    fn run(&self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        let mut s = self.shared.lock().unwrap();
        s.log.push((sql.to_string(), params.to_vec()));
        if let Some((_, message)) = s.fails.iter().find(|(p, _)| sql.starts_with(p.as_str())) {
            return Err(DriverError::new(message.clone()));
        }
        let rows = s.replies.iter().find(|(n, _)| sql.contains(n.as_str())).map(|(_, r)| r.clone()).unwrap_or_default();
        Ok(ExecutionResult { row_count: rows.len() as u64, rows, ..Default::default() })
    }
}

#[async_trait]
impl DriverPool for FakePool {
    fn kind(&self) -> DbDriver {
        self.kind
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn ping(&self, _target: Option<&str>) -> DriverResult<()> {
        Ok(())
    }

    async fn run_statement(&self, statement: &Statement, _opts: &RunOptions) -> DriverResult<ExecutionResult> {
        self.run(statement.sql(), &[])
    }

    async fn schema(&self, _target: Option<&str>) -> DriverResult<DbSchema> {
        Ok(DbSchema::default())
    }

    async fn session(&self) -> DriverResult<Box<dyn Session>> {
        self.shared.lock().unwrap().sessions += 1;
        Ok(Box::new(FakeSession(self.clone())))
    }

    async fn close(&self) {}
}

struct FakeSession(FakePool);

#[async_trait]
impl Session for FakeSession {
    async fn query(&mut self, sql: &str, params: &[Value]) -> DriverResult<ExecutionResult> {
        self.0.run(sql, params)
    }

    async fn close(self: Box<Self>, discard: bool) {
        self.0.shared.lock().unwrap().closed.push(discard);
    }
}
