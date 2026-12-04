//! One run of a task, as its owner: the backup file or the SQL script.

use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::Duration,
};

use chrono::Utc;
use dblumi_api::run::RunOptions;
use dblumi_base::{decide, ApiError, AppState};
use dblumi_engine::{
    dblumi_driver::{
        async_trait,
        scan::{scan_options_for, split_statements},
        BatchHooks, DbDriver, ExecutionResult, SchemaItemType, Statement,
    },
    error_message, fetch_schema, pool_of, resolve_in, run_batch, CatalogError,
};
use serde_json::Value;
use tokio::sync::Notify;

use crate::store::{self, Outcome, RunRow, TaskRow};

/// The longest a run may take.
const RUN_TIMEOUT: Duration = Duration::from_secs(3 * 3600);

/// Runs of this process: task id → run id.
static RUNNING: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
static IDLE: LazyLock<Notify> = LazyLock::new(Notify::new);

fn running() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    RUNNING.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn is_running(task_id: &str) -> bool {
    running().contains_key(task_id)
}

/// Starts a run in the background; 409 when the task is already running here.
pub async fn start(state: AppState, task: TaskRow) -> Result<RunRow, ApiError> {
    {
        let mut map = running();
        if map.contains_key(&task.id) {
            return Err(ApiError::new(409, "This task is already running."));
        }
        map.insert(task.id.clone(), String::new());
    }
    let run = match store::insert_run(&state.db, &task.id).await {
        Ok(r) => r,
        Err(e) => {
            running().remove(&task.id);
            return Err(e);
        }
    };
    running().insert(task.id.clone(), run.id.clone());
    let r = run.clone();
    tokio::spawn(async move {
        let outcome = match tokio::time::timeout(RUN_TIMEOUT, execute(&state, &task, &r)).await {
            Ok(o) => o,
            Err(_) => failure("The run took too long and was stopped."),
        };
        if let Err(e) = store::finish_run(&state.db, &r, &outcome).await {
            log::error!("task {}: cannot record the run: {e:?}", task.id);
        }
        if outcome.status == "success" {
            match store::prune(&state.db, &task.id, task.retention).await {
                Ok(files) => {
                    let dir = PathBuf::from(&state.config.backup_dir);
                    for f in files {
                        if let Some(p) = safe_path(&dir, &f) {
                            let _ = tokio::fs::remove_file(p).await;
                        }
                    }
                }
                Err(e) => log::error!("task {}: retention: {e:?}", task.id),
            }
        }
        log::info!("task {} ({}): {} — {}", task.id, task.name, outcome.status, outcome.message);
        let mut map = running();
        map.remove(&task.id);
        if map.is_empty() {
            IDLE.notify_waiters();
        }
    });
    Ok(run)
}

/// Waits up to `grace` for the runs of this process, then marks those still
/// going as interrupted.
pub async fn drain(state: &AppState, grace: Duration) {
    let deadline = tokio::time::Instant::now() + grace;
    loop {
        let idle = IDLE.notified();
        if running().is_empty() {
            return;
        }
        if tokio::time::timeout_at(deadline, idle).await.is_err() {
            break;
        }
    }
    let ids: Vec<String> = running().values().filter(|v| !v.is_empty()).cloned().collect();
    log::warn!("{} scheduled task run(s) interrupted by the shutdown", ids.len());
    let _ = store::interrupt_runs(&state.db, ids).await;
}

fn failure(message: impl Into<String>) -> Outcome {
    Outcome { status: "error", message: message.into(), output_path: None, size_bytes: None, disable: false }
}

async fn execute(state: &AppState, task: &TaskRow, run: &RunRow) -> Outcome {
    let owner = task.user_id.clone();
    match state.db.call(move |c| decide::principal(c, &owner)).await {
        Ok(Some(p)) if p.is_admin => {}
        Ok(_) => {
            return Outcome {
                disable: true,
                ..failure("The owner of the task is no longer an administrator: the task is disabled.")
            }
        }
        Err(e) => return failure(format!("{e:?}")),
    }
    if task.kind == "api_run" {
        return api_run(state, task, run).await;
    }
    let conn = match resolve_in(state, &task.connection_id, &task.user_id, task.database.clone()).await {
        Ok(c) => c,
        Err(CatalogError::Connection(_)) => {
            return Outcome {
                disable: true,
                ..failure("The owner of the task can no longer use this connection: the task is disabled.")
            }
        }
        Err(CatalogError::Api(e)) => return failure(format!("{e:?}")),
    };
    match task.kind.as_str() {
        "backup" => backup(state, task, run, &conn).await,
        "sql" => script(state, task, &conn).await,
        other => failure(format!("Unknown task kind '{other}'.")),
    }
}

fn opt_bool(options: &serde_json::Map<String, Value>, key: &str, default: bool) -> bool {
    options.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// The run of an `api_run` task's options (one iteration, or one per row of its dataset).
pub fn api_run_options(options: &serde_json::Map<String, Value>) -> RunOptions {
    let id = |key: &str| options.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    RunOptions {
        folder_id: id("folderId"),
        environment_id: id("environmentId"),
        dataset_id: id("datasetId"),
        iterations: 1,
        stop_on_failure: opt_bool(options, "stopOnFailure", false),
        ..RunOptions::default()
    }
}

/// One line about a run report: counts, then the first failure.
pub fn api_run_summary(report: &Value) -> (bool, String) {
    let s = &report["summary"];
    let n = |k: &str| s[k].as_u64().unwrap_or(0);
    let mut message = format!(
        "{}/{} request(s) passed, {}/{} assertion(s)",
        n("passed"),
        n("requests") - n("skipped"),
        n("assertsPassed"),
        n("asserts")
    );
    if n("skipped") > 0 {
        message.push_str(&format!(", {} skipped", n("skipped")));
    }
    let warnings = report["warnings"].as_array().map_or(0, Vec::len);
    if warnings > 0 {
        message.push_str(&format!(", {warnings} request(s) with JavaScript not run"));
    }
    let results = report["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let first_failure = results.iter().find_map(|r| {
        let name = r["name"].as_str().unwrap_or("?");
        if let Some(e) = r["error"].as_str() {
            return Some(format!("{name}: {e}"));
        }
        r["asserts"].as_array()?.iter().find(|a| a["passed"] == Value::Bool(false)).map(|a| {
            format!("{name}: {} — {}", a["name"].as_str().unwrap_or(""), a["error"].as_str().unwrap_or(""))
        })
    });
    let failed = n("failed") > 0;
    if let Some(f) = first_failure.filter(|_| failed) {
        message.push_str(&format!(". First failure: {f}"));
    }
    (!failed, message)
}

/// Runs the collection as the owner (their access and personal variable
/// values apply); the JUnit report is kept as the run's file.
async fn api_run(state: &AppState, task: &TaskRow, run: &RunRow) -> Outcome {
    let opts = api_run_options(&task.options);
    let report = match dblumi_api::run::run_collection(state, &task.user_id, &task.connection_id, &opts).await {
        Ok(r) => r,
        Err(ApiError::Problem(status, title)) if status.as_u16() == 404 => {
            return Outcome { disable: true, ..failure(format!("{title} The task is disabled.")) }
        }
        Err(ApiError::Problem(_, title)) => return failure(title),
        Err(e) => return failure(format!("{e:?}")),
    };
    let (ok, message) = api_run_summary(&report);
    let name = report["collection"]["name"].as_str().unwrap_or("collection").to_string();
    let xml = dblumi_api::run::junit(&report, &name);
    let relative = format!("{}/{}-{}-{}.xml", task.id, Utc::now().format("%Y%m%d-%H%M%S"), slug(&task.name), &run.id[..8]);
    let dir = PathBuf::from(&state.config.backup_dir);
    let written = tokio::task::spawn_blocking(move || write_file(&dir, &relative, xml.as_bytes(), false).map(|n| (relative, n)))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    let (output_path, size_bytes) = match written {
        Ok((p, n)) => (Some(p), Some(n as i64)),
        Err(e) => {
            log::warn!("task {}: cannot write the report: {e}", task.id);
            (None, None)
        }
    };
    Outcome { status: if ok { "success" } else { "error" }, message, output_path, size_bytes, disable: false }
}

/// `-- …` for SQL, `// …` for mongosh; redis-cli files take no comments.
fn header(driver: DbDriver, text: &str) -> String {
    match driver {
        DbDriver::Redis => String::new(),
        DbDriver::Mongodb => format!("// {text}\n\n"),
        _ => format!("-- {text}\n\n"),
    }
}

fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_matches('-').chars().take(40).collect();
    if s.is_empty() {
        "backup".into()
    } else {
        s
    }
}

async fn backup(state: &AppState, task: &TaskRow, run: &RunRow, conn: &dblumi_engine::ResolvedConnection) -> Outcome {
    let driver = conn.driver();
    let result = async {
        let pool = pool_of(state, conn).await?;
        let tables: Vec<String> = match task.options.get("tables").and_then(Value::as_array) {
            Some(list) if !list.is_empty() => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ if driver == DbDriver::Redis => vec!["*".to_string()],
            _ => fetch_schema(state, conn)
                .await?
                .tables
                .into_iter()
                .filter(|t| t.kind == SchemaItemType::Table)
                .map(|t| t.name)
                .collect(),
        };
        let include_data = opt_bool(&task.options, "includeData", true);
        let target = conn.target();
        let mut parts = Vec::with_capacity(tables.len());
        for table in &tables {
            parts.push(pool.dump_table(table, include_data, target.as_deref()).await?);
        }
        Ok::<_, dblumi_engine::dblumi_driver::DriverError>((tables.len(), parts.join("\n\n")))
    }
    .await;
    let (count, body) = match result {
        Ok(r) => r,
        Err(e) => return failure(error_message(&e, "Backup failed")),
    };
    let ext = match driver {
        DbDriver::Mongodb => "js",
        DbDriver::Redis => "redis",
        _ => "sql",
    };
    let compress = opt_bool(&task.options, "compress", false);
    let stamp = Utc::now();
    let file = format!(
        "{}-{}-{}.{ext}{}",
        stamp.format("%Y%m%d-%H%M%S"),
        slug(&task.name),
        &run.id[..8],
        if compress { ".gz" } else { "" }
    );
    let relative = format!("{}/{file}", task.id);
    let what = match &task.database {
        Some(db) => format!("{} / {db}", task.connection_name.as_deref().unwrap_or("?")),
        None => task.connection_name.clone().unwrap_or_default(),
    };
    let content = format!(
        "{}{body}\n",
        header(driver, &format!("dblumi backup \"{}\" of {what} — {}", task.name, dblumi_base::time::iso(stamp)))
    );
    let dir = PathBuf::from(&state.config.backup_dir);
    let written = tokio::task::spawn_blocking(move || write_file(&dir, &relative, content.as_bytes(), compress).map(|n| (relative, n)))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    match written {
        Ok((relative, size)) => Outcome {
            status: "success",
            message: format!("{count} object(s) saved"),
            output_path: Some(relative),
            size_bytes: Some(size as i64),
            disable: false,
        },
        Err(e) => failure(format!("Cannot write the backup file: {e}")),
    }
}

/// Writes `BACKUP_DIR/relative` through a `.part` file renamed at the end.
fn write_file(dir: &Path, relative: &str, bytes: &[u8], compress: bool) -> std::io::Result<u64> {
    use std::io::Write;
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = path.with_extension(format!("{}.part", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    {
        let file = std::io::BufWriter::new(std::fs::File::create(&part)?);
        if compress {
            let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            gz.write_all(bytes)?;
            gz.finish()?.flush()?;
        } else {
            let mut file = file;
            file.write_all(bytes)?;
            file.flush()?;
        }
    }
    std::fs::rename(&part, &path)?;
    Ok(std::fs::metadata(&path)?.len())
}

/// `BACKUP_DIR/relative` when `relative` only names files below it.
pub fn safe_path(dir: &Path, relative: &str) -> Option<PathBuf> {
    let rel = Path::new(relative);
    if relative.is_empty() || relative.contains('\\') || relative.contains(':') {
        return None;
    }
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(dir.join(rel))
}

#[derive(Default)]
struct Counts {
    statements: usize,
    rows: u64,
}

#[async_trait]
impl BatchHooks for Counts {
    async fn on_start(&mut self, _index: usize) {}
    async fn on_result(&mut self, _index: usize, result: ExecutionResult) {
        self.statements += 1;
        self.rows += result.row_count;
    }
}

async fn script(state: &AppState, task: &TaskRow, conn: &dblumi_engine::ResolvedConnection) -> Outcome {
    let driver = conn.driver();
    let sql = task.options.get("sql").and_then(Value::as_str).unwrap_or("");
    let statements: Vec<Statement> =
        split_statements(sql, scan_options_for(Some(driver))).into_iter().map(|s| Statement::Sql(s.text)).collect();
    if statements.is_empty() {
        return failure("The script is empty.");
    }
    let total = statements.len();
    let mut counts = Counts::default();
    let result = async {
        let pool = pool_of(state, conn).await?;
        run_batch(pool.as_ref(), &statements, 1000, conn.target(), &mut counts).await
    }
    .await;
    match result {
        Ok(()) => Outcome {
            status: "success",
            message: format!("{} statement(s) executed, {} row(s)", counts.statements, counts.rows),
            output_path: None,
            size_bytes: None,
            disable: false,
        },
        Err(e) => failure(format!(
            "Statement {} of {total} failed: {}",
            counts.statements + 1,
            error_message(&e, "Execution failed")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_paths_stay_inside() {
        let dir = Path::new("backups");
        assert_eq!(safe_path(dir, "abc/2026.sql"), Some(dir.join("abc").join("2026.sql")));
        for bad in ["", "../x.sql", "abc/../../x", "/etc/passwd", "C:/x", "a\\..\\b", "./a"] {
            assert_eq!(safe_path(dir, bad), None, "{bad}");
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Nightly backup: Prod (EU)!"), "nightly-backup-prod-eu");
        assert_eq!(slug("ééé"), "backup");
    }
}
