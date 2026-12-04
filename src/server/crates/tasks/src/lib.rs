//! Scheduled tasks: database backups and SQL scripts run on a cron schedule
//! by a background worker, as the user who created them.
//!
//! Backups are written below `BACKUP_DIR` (`<taskId>/<date>-<name>-<run>.sql[.gz]`),
//! the oldest ones removed beyond the task's retention. Several replicas may
//! run the worker: a due occurrence is claimed by updating its `next_run_at`
//! only if it is still the one read. `TASKS_WORKER=false` keeps a process
//! from running the scheduled ones.

pub mod cron;
mod routes;
mod runner;
mod store;
mod worker;

use axum::Router;
use dblumi_base::AppState;

pub use worker::{start, tick, Worker};

/// `/api/v1/tasks/...`.
pub fn routes() -> Router<AppState> {
    routes::router()
}
