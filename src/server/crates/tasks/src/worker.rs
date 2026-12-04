//! The background loop that starts the due tasks.

use std::time::Duration;

use chrono::Utc;
use dblumi_base::AppState;
use tokio::{sync::watch, task::JoinHandle};

use crate::{runner, store};

const TICK: Duration = Duration::from_secs(30);
/// How long the shutdown waits for the runs in progress.
const GRACE: Duration = Duration::from_secs(30);

/// The worker of this process. `stop` it on shutdown.
pub struct Worker {
    state: AppState,
    stop: watch::Sender<bool>,
    handle: Option<JoinHandle<()>>,
}

/// Starts the loop unless `TASKS_WORKER=false` (runs started with "Run now"
/// still happen in this process).
pub fn start(state: AppState) -> Worker {
    let (stop, mut stopped) = watch::channel(false);
    let handle = if state.config.tasks_worker {
        let s = state.clone();
        log::info!("Scheduled tasks worker started (backups in {})", s.config.backup_dir);
        Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    _ = stopped.changed() => break,
                }
                tick(&s).await;
            }
        }))
    } else {
        log::info!("Scheduled tasks worker disabled (TASKS_WORKER=false)");
        None
    };
    Worker { state, stop, handle }
}

/// Starts the runs of the tasks due now.
pub async fn tick(state: &AppState) {
    let due = match store::claim_due(&state.db, Utc::now()).await {
        Ok(d) => d,
        Err(e) => {
            log::error!("scheduled tasks: {e:?}");
            return;
        }
    };
    for task in due {
        if runner::is_running(&task.id) {
            log::warn!("task {} ({}) skipped: the previous run is not over", task.id, task.name);
            continue;
        }
        if let Err(e) = runner::start(state.clone(), task).await {
            log::error!("scheduled tasks: cannot start a run: {e:?}");
        }
    }
}

impl Worker {
    /// Stops the loop, then waits a little for the runs in progress.
    pub async fn stop(mut self) {
        let _ = self.stop.send(true);
        if let Some(h) = self.handle.take() {
            let _ = h.await;
        }
        runner::drain(&self.state, GRACE).await;
    }
}
