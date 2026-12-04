//! The `scheduled_tasks` and `task_runs` rows.

use chrono::{DateTime, Utc};
use dblumi_base::{
    db::{Conn, SqlResult, Statement},
    params,
    time::iso,
    ApiError, Db,
};
use serde_json::{json, Map, Value};

use crate::cron::{parse_timezone, Cron};

/// Runs kept per task; older ones (and their files) are removed.
pub const HISTORY_LIMIT: i64 = 100;

#[derive(Clone, Debug)]
pub struct TaskRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub kind: String,
    pub connection_id: String,
    pub database: Option<String>,
    pub options: Map<String, Value>,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    pub retention: i64,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub owner_email: Option<String>,
    pub owner_name: Option<String>,
    pub connection_name: Option<String>,
}

const SELECT_TASK: &str = r#"SELECT t.id, t.user_id, t.name, t.kind, t.connection_id, t."database", t.options, t.cron, t.timezone,
 t.enabled, t.retention, t.last_run_at, t.last_status, t.next_run_at, t.created_at, t.updated_at, u.email, u.name, c.name
 FROM scheduled_tasks t LEFT JOIN users u ON u.id = t.user_id LEFT JOIN connections c ON c.id = t.connection_id"#;

fn read_task(s: &Statement) -> SqlResult<TaskRow> {
    let options: String = s.read(6)?;
    Ok(TaskRow {
        id: s.read(0)?,
        user_id: s.read(1)?,
        name: s.read(2)?,
        kind: s.read(3)?,
        connection_id: s.read(4)?,
        database: s.read(5)?,
        options: serde_json::from_str(&options).unwrap_or_default(),
        cron: s.read(7)?,
        timezone: s.read(8)?,
        enabled: s.read::<i64, _>(9)? != 0,
        retention: s.read(10)?,
        last_run_at: s.read(11)?,
        last_status: s.read(12)?,
        next_run_at: s.read(13)?,
        created_at: s.read(14)?,
        updated_at: s.read(15)?,
        owner_email: s.read(16)?,
        owner_name: s.read(17)?,
        connection_name: s.read(18)?,
    })
}

impl TaskRow {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "userId": self.user_id,
            "ownerEmail": self.owner_email,
            "ownerName": self.owner_name,
            "name": self.name,
            "kind": self.kind,
            "connectionId": self.connection_id,
            "connectionName": self.connection_name,
            "database": self.database,
            "options": self.options,
            "cron": self.cron,
            "timezone": self.timezone,
            "enabled": self.enabled,
            "retention": self.retention,
            "lastRunAt": self.last_run_at,
            "lastStatus": self.last_status,
            "nextRunAt": self.next_run_at,
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
        })
    }
}

#[derive(Clone, Debug)]
pub struct RunRow {
    pub id: String,
    pub task_id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: String,
    pub message: Option<String>,
    /// Relative to `BACKUP_DIR`, `/`-separated.
    pub output_path: Option<String>,
    pub size_bytes: Option<i64>,
}

const SELECT_RUN: &str =
    "SELECT id, task_id, started_at, finished_at, status, message, output_path, size_bytes FROM task_runs";

fn read_run(s: &Statement) -> SqlResult<RunRow> {
    Ok(RunRow {
        id: s.read(0)?,
        task_id: s.read(1)?,
        started_at: s.read(2)?,
        finished_at: s.read(3)?,
        status: s.read(4)?,
        message: s.read(5)?,
        output_path: s.read(6)?,
        size_bytes: s.read(7)?,
    })
}

impl RunRow {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "taskId": self.task_id,
            "startedAt": self.started_at,
            "finishedAt": self.finished_at,
            "status": self.status,
            "message": self.message,
            "fileName": self.output_path.as_deref().and_then(|p| p.rsplit('/').next()),
            "sizeBytes": self.size_bytes,
        })
    }
}

/// The next run of an enabled task after `after`, as stored.
pub fn next_run(cron: &str, timezone: &str, enabled: bool, after: DateTime<Utc>) -> Option<String> {
    if !enabled {
        return None;
    }
    let cron = Cron::parse(cron).ok()?;
    let tz = parse_timezone(timezone).ok()?;
    cron.next_after(after, tz).map(iso)
}

pub async fn list_tasks(db: &Db, user_id: Option<String>) -> Result<Vec<TaskRow>, ApiError> {
    db.call(move |c| match user_id {
        Some(u) => c.query_all(&format!("{SELECT_TASK} WHERE t.user_id = ? ORDER BY t.name, t.id"), params![u], read_task),
        None => c.query_all(&format!("{SELECT_TASK} ORDER BY t.name, t.id"), &[], read_task),
    })
    .await
}

pub fn get_task_in(c: &Conn, id: &str) -> SqlResult<Option<TaskRow>> {
    c.query_opt(&format!("{SELECT_TASK} WHERE t.id = ?"), params![id], read_task)
}

pub async fn get_task(db: &Db, id: &str) -> Result<Option<TaskRow>, ApiError> {
    let id = id.to_string();
    db.call(move |c| get_task_in(c, &id)).await
}

pub struct TaskInput {
    pub name: String,
    pub kind: String,
    pub connection_id: String,
    pub database: Option<String>,
    pub options: Map<String, Value>,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    pub retention: i64,
}

pub async fn insert_task(db: &Db, user_id: &str, input: TaskInput) -> Result<TaskRow, ApiError> {
    let id = uuid::Uuid::new_v4().to_string();
    let user_id = user_id.to_string();
    let now = Utc::now();
    let next = next_run(&input.cron, &input.timezone, input.enabled, now);
    let stamp = iso(now);
    let options = Value::Object(input.options).to_string();
    db.call(move |c| {
        c.execute(
            r#"INSERT INTO scheduled_tasks (id, user_id, name, kind, connection_id, "database", options, cron, timezone, enabled,
             retention, next_run_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
            params![
                id.as_str(),
                user_id,
                input.name,
                input.kind,
                input.connection_id,
                input.database,
                options,
                input.cron,
                input.timezone,
                input.enabled as i64,
                input.retention,
                next,
                stamp.as_str(),
                stamp.as_str()
            ],
        )?;
        get_task_in(c, &id).map(|t| t.expect("inserted task"))
    })
    .await
}

pub async fn update_task(db: &Db, id: &str, input: TaskInput) -> Result<TaskRow, ApiError> {
    let id = id.to_string();
    let now = Utc::now();
    let next = next_run(&input.cron, &input.timezone, input.enabled, now);
    let stamp = iso(now);
    let options = Value::Object(input.options).to_string();
    db.call(move |c| {
        c.execute(
            r#"UPDATE scheduled_tasks SET name = ?, kind = ?, connection_id = ?, "database" = ?, options = ?, cron = ?, timezone = ?,
             enabled = ?, retention = ?, next_run_at = ?, updated_at = ? WHERE id = ?"#,
            params![
                input.name,
                input.kind,
                input.connection_id,
                input.database,
                options,
                input.cron,
                input.timezone,
                input.enabled as i64,
                input.retention,
                next,
                stamp,
                id.as_str()
            ],
        )?;
        get_task_in(c, &id).map(|t| t.expect("updated task"))
    })
    .await
}

pub async fn delete_task(db: &Db, id: &str) -> Result<(), ApiError> {
    let id = id.to_string();
    db.call(move |c| c.execute("DELETE FROM scheduled_tasks WHERE id = ?", params![id]).map(|_| ())).await
}

/// Takes the due tasks for this process: the `next_run_at` it read is
/// replaced by the following run only if nobody else did it first, so that
/// several replicas never run the same occurrence twice.
pub async fn claim_due(db: &Db, now: DateTime<Utc>) -> Result<Vec<TaskRow>, ApiError> {
    let stamp = iso(now);
    db.call(move |c| {
        let due = c.query_all(
            &format!("{SELECT_TASK} WHERE t.enabled = 1 AND t.next_run_at IS NOT NULL AND t.next_run_at <= ? ORDER BY t.next_run_at"),
            params![stamp.as_str()],
            read_task,
        )?;
        let mut claimed = Vec::new();
        for mut task in due {
            let next = next_run(&task.cron, &task.timezone, true, now);
            let changed = c.execute(
                "UPDATE scheduled_tasks SET next_run_at = ? WHERE id = ? AND next_run_at = ? AND enabled = 1",
                params![next.clone(), task.id.as_str(), task.next_run_at.clone()],
            )?;
            if changed == 1 {
                if next.is_none() {
                    // An expression that never runs again (or a broken one): stop.
                    c.execute("UPDATE scheduled_tasks SET enabled = 0 WHERE id = ?", params![task.id.as_str()])?;
                }
                task.next_run_at = next;
                claimed.push(task);
            }
        }
        Ok(claimed)
    })
    .await
}

pub async fn insert_run(db: &Db, task_id: &str) -> Result<RunRow, ApiError> {
    let run = RunRow {
        id: uuid::Uuid::new_v4().to_string(),
        task_id: task_id.to_string(),
        started_at: dblumi_base::time::now_iso(),
        finished_at: None,
        status: "running".into(),
        message: None,
        output_path: None,
        size_bytes: None,
    };
    let r = run.clone();
    db.call(move |c| {
        c.execute(
            "INSERT INTO task_runs (id, task_id, started_at, status) VALUES (?, ?, ?, 'running')",
            params![r.id, r.task_id, r.started_at],
        )
    })
    .await?;
    Ok(run)
}

pub struct Outcome {
    pub status: &'static str,
    pub message: String,
    pub output_path: Option<String>,
    pub size_bytes: Option<i64>,
    /// The owner lost access to the connection: the task is disabled.
    pub disable: bool,
}

/// Records the end of a run on the run and its task.
pub async fn finish_run(db: &Db, run: &RunRow, outcome: &Outcome) -> Result<(), ApiError> {
    let (run_id, task_id, started) = (run.id.clone(), run.task_id.clone(), run.started_at.clone());
    let (status, message, path, size, disable) =
        (outcome.status, outcome.message.clone(), outcome.output_path.clone(), outcome.size_bytes, outcome.disable);
    db.call(move |c| {
        c.execute(
            "UPDATE task_runs SET finished_at = ?, status = ?, message = ?, output_path = ?, size_bytes = ? WHERE id = ?",
            params![dblumi_base::time::now_iso(), status, message, path, size, run_id],
        )?;
        c.execute(
            "UPDATE scheduled_tasks SET last_run_at = ?, last_status = ? WHERE id = ?",
            params![started, status, task_id.as_str()],
        )?;
        if disable {
            c.execute("UPDATE scheduled_tasks SET enabled = 0, next_run_at = NULL WHERE id = ?", params![task_id])?;
        }
        Ok(())
    })
    .await
}

pub async fn list_runs(db: &Db, task_id: &str, limit: i64) -> Result<Vec<RunRow>, ApiError> {
    let task_id = task_id.to_string();
    db.call(move |c| {
        c.query_all(
            &format!("{SELECT_RUN} WHERE task_id = ? ORDER BY started_at DESC, id DESC LIMIT ?"),
            params![task_id, limit],
            read_run,
        )
    })
    .await
}

pub async fn get_run(db: &Db, run_id: &str) -> Result<Option<RunRow>, ApiError> {
    let run_id = run_id.to_string();
    db.call(move |c| c.query_opt(&format!("{SELECT_RUN} WHERE id = ?"), params![run_id], read_run)).await
}

/// Forgets the files of the backups beyond `retention` and the runs beyond
/// [`HISTORY_LIMIT`]: the relative paths of the files to delete.
pub async fn prune(db: &Db, task_id: &str, retention: i64) -> Result<Vec<String>, ApiError> {
    let task_id = task_id.to_string();
    db.call(move |c| {
        let with_files: Vec<(String, String)> = c.query_all(
            "SELECT id, output_path FROM task_runs WHERE task_id = ? AND output_path IS NOT NULL ORDER BY started_at DESC, id DESC",
            params![task_id.as_str()],
            |s| Ok((s.read(0)?, s.read(1)?)),
        )?;
        let mut files = Vec::new();
        for (id, path) in with_files.into_iter().skip(retention.max(0) as usize) {
            c.execute("UPDATE task_runs SET output_path = NULL WHERE id = ?", params![id])?;
            files.push(path);
        }
        let old: Vec<(String, Option<String>)> = c.query_all(
            "SELECT id, output_path FROM task_runs WHERE task_id = ? AND status <> 'running' ORDER BY started_at DESC, id DESC",
            params![task_id.as_str()],
            |s| Ok((s.read(0)?, s.read(1)?)),
        )?;
        for (id, path) in old.into_iter().skip(HISTORY_LIMIT as usize) {
            c.execute("DELETE FROM task_runs WHERE id = ?", params![id])?;
            files.extend(path);
        }
        Ok(files)
    })
    .await
}

/// Runs left `running` by this process (shutdown) are marked as failed.
pub async fn interrupt_runs(db: &Db, run_ids: Vec<String>) -> Result<(), ApiError> {
    db.call(move |c| {
        for id in run_ids {
            c.execute(
                "UPDATE task_runs SET status = 'error', finished_at = ?, message = ? WHERE id = ? AND status = 'running'",
                params![dblumi_base::time::now_iso(), "Interrupted: the server stopped during the run", id],
            )?;
        }
        Ok(())
    })
    .await
}
