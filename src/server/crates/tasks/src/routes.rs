//! `/api/v1/tasks`: scheduled tasks of the user (all of them for admins),
//! their runs and the backup files.

use std::path::PathBuf;

use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_engine::{dblumi_driver::DbDriver, resolve, CatalogError};
use serde_json::{json, Map, Value};

use crate::{
    cron::{parse_timezone, Cron},
    runner,
    store::{self, TaskInput, TaskRow},
};

type ApiResult<T> = Result<T, ApiError>;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/tasks", get(list).post(create))
        .route("/api/v1/tasks/schedule-preview", post(preview))
        .route("/api/v1/tasks/runs/{run_id}/download", get(download))
        .route("/api/v1/tasks/{id}", get(read).put(update).delete(remove))
        .route("/api/v1/tasks/{id}/run", post(run_now))
        .route("/api/v1/tasks/{id}/runs", get(runs))
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

/// Tasks run on the server: only administrators see and schedule them.
fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.is_admin() {
        Ok(())
    } else {
        Err(ApiError::new(403, "Réservé aux administrateurs."))
    }
}

async fn visible(state: &AppState, user: &AuthUser, id: &str) -> ApiResult<TaskRow> {
    require_admin(user)?;
    match store::get_task(&state.db, id).await? {
        Some(t) => Ok(t),
        _ => Err(ApiError::new(404, "Task not found.")),
    }
}

fn str_field<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str).map(str::trim)
}

/// The body of create/update, checked (without the connection).
fn parse_input(body: &Value) -> ApiResult<TaskInput> {
    if !body.is_object() {
        return Err(bad("Expected a JSON object."));
    }
    let name = str_field(body, "name").unwrap_or("");
    if name.is_empty() || name.chars().count() > 200 {
        return Err(bad("name: 1 to 200 characters."));
    }
    let kind = str_field(body, "kind").unwrap_or("backup");
    if !["backup", "sql", "api_run"].contains(&kind) {
        return Err(bad("kind: expected 'backup', 'sql' or 'api_run'."));
    }
    let raw = match body.get("options") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        _ => return Err(bad("options: expected an object.")),
    };
    // An API run's "connection" is its collection (a collection is a connection).
    let connection_id = if kind == "api_run" {
        raw.get("collectionId").and_then(Value::as_str).or_else(|| str_field(body, "connectionId")).map(str::trim)
    } else {
        str_field(body, "connectionId")
    };
    let connection_id = connection_id.filter(|s| !s.is_empty()).ok_or_else(|| {
        bad(if kind == "api_run" { "options.collectionId is required." } else { "connectionId is required." })
    })?;
    let database = match body.get("database") {
        _ if kind == "api_run" => None,
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        _ => return Err(bad("database: expected a string.")),
    };
    let cron = str_field(body, "cron").unwrap_or("");
    Cron::parse(cron).map_err(|e| bad(format!("cron: {e}")))?;
    let timezone = str_field(body, "timezone").filter(|s| !s.is_empty()).unwrap_or("UTC");
    parse_timezone(timezone).map_err(|e| bad(format!("timezone: {e}")))?;
    let enabled = match body.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        _ => return Err(bad("enabled: expected a boolean.")),
    };
    let retention = match body.get("retention") {
        None | Some(Value::Null) => 7,
        Some(v) => v.as_i64().filter(|n| (1..=1000).contains(n)).ok_or_else(|| bad("retention: an integer from 1 to 1000."))?,
    };
    let mut options = Map::new();
    if kind == "api_run" {
        options.insert("collectionId".into(), Value::String(connection_id.to_string()));
        for key in ["folderId", "environmentId", "datasetId"] {
            match raw.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if s.trim().is_empty() => {}
                Some(Value::String(s)) if s.len() <= 200 => {
                    options.insert(key.into(), Value::String(s.trim().to_string()));
                }
                _ => return Err(bad(format!("options.{key}: expected an identifier."))),
            }
        }
        match raw.get("stopOnFailure") {
            None | Some(Value::Null) => {}
            Some(Value::Bool(b)) => {
                options.insert("stopOnFailure".into(), Value::Bool(*b));
            }
            _ => return Err(bad("options.stopOnFailure: expected a boolean.")),
        }
    } else if kind == "backup" {
        match raw.get("tables") {
            None | Some(Value::Null) => {}
            Some(Value::Array(list)) => {
                let mut tables = Vec::new();
                for t in list {
                    match t.as_str().map(str::trim) {
                        Some(s) if !s.is_empty() && s.len() <= 500 => tables.push(Value::String(s.to_string())),
                        _ => return Err(bad("options.tables: expected table names.")),
                    }
                }
                if !tables.is_empty() {
                    options.insert("tables".into(), Value::Array(tables));
                }
            }
            _ => return Err(bad("options.tables: expected an array.")),
        }
        for key in ["includeData", "compress"] {
            match raw.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::Bool(b)) => {
                    options.insert(key.into(), Value::Bool(*b));
                }
                _ => return Err(bad(format!("options.{key}: expected a boolean."))),
            }
        }
    } else {
        let sql = raw.get("sql").and_then(Value::as_str).unwrap_or("").trim();
        if sql.is_empty() || sql.len() > 200_000 {
            return Err(bad("options.sql: the script to run is required (200 000 characters at most)."));
        }
        options.insert("sql".into(), Value::String(sql.to_string()));
    }
    Ok(TaskInput {
        name: name.to_string(),
        kind: kind.to_string(),
        connection_id: connection_id.to_string(),
        database,
        options,
        cron: cron.to_string(),
        timezone: timezone.to_string(),
        enabled,
        retention,
    })
}

/// The owner must be able to use the connection, of a driver the kind
/// supports; for an API run, the collection and what the options name.
async fn check_connection(state: &AppState, owner: &str, input: &TaskInput) -> ApiResult<()> {
    if input.kind == "api_run" {
        let opts = runner::api_run_options(&input.options);
        return dblumi_api::run::check(state, owner, &input.connection_id, &opts).await;
    }
    let conn = match resolve(state, &input.connection_id, owner).await {
        Ok(c) => c,
        Err(CatalogError::Connection(_)) => return Err(ApiError::new(404, "Connection not found.")),
        Err(CatalogError::Api(e)) => return Err(e),
    };
    let driver = conn.driver();
    if driver == DbDriver::Http {
        return Err(bad("Une collection d'API ne peut pas être planifiée."));
    }
    if input.kind == "sql" && !driver.is_sql() {
        return Err(bad(format!("SQL scripts cannot run on {}.", driver.label())));
    }
    Ok(())
}

async fn list(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let tasks = store::list_tasks(&state.db, None).await?;
    let tasks: Vec<Value> = tasks
        .iter()
        .map(|t| {
            let mut v = t.to_json();
            v["running"] = Value::Bool(runner::is_running(&t.id));
            v
        })
        .collect();
    Ok(Json(json!({ "tasks": tasks })))
}

async fn create(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    require_admin(&user)?;
    let input = parse_input(&body)?;
    check_connection(&state, &user.id, &input).await?;
    let task = store::insert_task(&state.db, &user.id, input).await?;
    Ok((StatusCode::CREATED, Json(json!({ "task": task.to_json() }))).into_response())
}

async fn read(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let task = visible(&state, &user, &id).await?;
    Ok(Json(json!({ "task": task.to_json() })))
}

async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let task = visible(&state, &user, &id).await?;
    let input = parse_input(&body)?;
    // The task keeps running as its owner, even when an admin edits it.
    check_connection(&state, &task.user_id, &input).await?;
    let task = store::update_task(&state.db, &id, input).await?;
    Ok(Json(json!({ "task": task.to_json() })))
}

async fn remove(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<StatusCode> {
    require_admin(&user)?;
    let task = visible(&state, &user, &id).await?;
    store::delete_task(&state.db, &task.id).await?;
    if let Some(dir) = runner::safe_path(&PathBuf::from(&state.config.backup_dir), &task.id) {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn run_now(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    require_admin(&user)?;
    let task = visible(&state, &user, &id).await?;
    let run = runner::start(state, task).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run.to_json() }))).into_response())
}

async fn runs(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let task = visible(&state, &user, &id).await?;
    let runs = store::list_runs(&state.db, &task.id, store::HISTORY_LIMIT).await?;
    Ok(Json(json!({ "runs": runs.iter().map(store::RunRow::to_json).collect::<Vec<_>>() })))
}

async fn preview(user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Json<Value>> {
    require_admin(&user)?;
    let cron = Cron::parse(str_field(&body, "cron").unwrap_or("")).map_err(|e| bad(format!("cron: {e}")))?;
    let tz = parse_timezone(str_field(&body, "timezone").filter(|s| !s.is_empty()).unwrap_or("UTC"))
        .map_err(|e| bad(format!("timezone: {e}")))?;
    let runs: Vec<String> = cron.upcoming(Utc::now(), tz, 5).into_iter().map(dblumi_base::time::iso).collect();
    Ok(Json(json!({ "nextRuns": runs })))
}

async fn download(State(state): State<AppState>, user: AuthUser, Path(run_id): Path<String>) -> ApiResult<Response> {
    require_admin(&user)?;
    let not_found = || ApiError::new(404, "Backup file not found.");
    let run = store::get_run(&state.db, &run_id).await?.ok_or_else(not_found)?;
    visible(&state, &user, &run.task_id).await.map_err(|_| not_found())?;
    let relative = run.output_path.ok_or_else(not_found)?;
    let dir = PathBuf::from(&state.config.backup_dir);
    let path = runner::safe_path(&dir, &relative).ok_or_else(not_found)?;
    // Even through a symbolic link, the file must be inside BACKUP_DIR.
    let (Ok(root), Ok(real)) = (tokio::fs::canonicalize(&dir).await, tokio::fs::canonicalize(&path).await) else {
        return Err(not_found());
    };
    if !real.starts_with(&root) {
        return Err(not_found());
    }
    let file = tokio::fs::File::open(&real).await.map_err(|_| not_found())?;
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let name = relative.rsplit('/').next().unwrap_or("backup").replace('"', "");
    let kind = if name.ends_with(".gz") {
        "application/gzip"
    } else if name.ends_with(".xml") {
        "application/xml; charset=utf-8"
    } else {
        "text/plain; charset=utf-8"
    };
    let stream = futures_util::stream::unfold(file, |mut file| async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(Bytes::from(buf)), file))
            }
            Err(e) => Some((Err(e), file)),
        }
    });
    Ok((
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
