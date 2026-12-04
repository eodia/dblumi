//! # dblumi-transfer — data import and table sync
//!
//! Port of `routes/data-import.ts` + `services/data-import.service.ts`
//! (`POST /api/v1/import`) and `routes/data-sync.ts` +
//! `services/data-sync.service.ts` (`POST /api/v1/sync`). Files are parsed in
//! the browser: the import receives typed columns and rows as JSON. Both
//! routes stream their progress as Server-Sent Events.
//!
//! `POST /api/v1/import/map-columns` (AI column mapping) lives in the copilot
//! crate.

pub mod ai_generate;
mod ai_route;
pub mod import;
pub mod mongo;
pub mod sync;
mod zod;

#[cfg(test)]
mod fake;

use axum::{extract::State, response::Response, routing::post, Router};
use dblumi_base::{auth::AuthUser, validate::JsonBody, ApiError, AppState};
use dblumi_engine::dblumi_driver::DbDriver;
use dblumi_engine::{pool_of, resolve_in, sse_response, type_error};
use serde_json::{json, Value};

use crate::import::{IfExists, ImportColumn, ImportRequest, IMPORT_TYPES};
use crate::sync::{SyncOptions, TableMapping};
use crate::zod::{at, Seg, Zod};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/import", post(import_data))
        .route("/api/v1/sync", post(sync_data))
        .merge(ai_route::routes())
}

// ── POST /import ─────────────────────────────

fn parse_import(body: &Value) -> Result<(String, ImportRequest), ApiError> {
    let mut z = Zod::new();
    let root: &[Seg] = &[];
    let Some(obj) = z.object(root, Some(body)) else {
        z.finish()?;
        unreachable!();
    };
    let key = |k: &'static str| vec![Seg::Key(k)];
    let connection_id = z.uuid(&key("connectionId"), obj.get("connectionId"));
    let table_name = z.string(&key("tableName"), obj.get("tableName"), Some(1), Some(200));
    let create_table = z.boolean(&key("createTable"), obj.get("createTable"));
    let if_exists = z.one_of_or(&key("ifExists"), obj.get("ifExists"), &["error", "append", "replace"], "error");

    let mut columns = Vec::new();
    if let Some(items) = z.array(&key("columns"), obj.get("columns"), Some(1), Some(500)) {
        for (i, item) in items.iter().enumerate() {
            let path = at(&key("columns"), Seg::Index(i));
            if let Some(col) = z.object(&path, Some(item)) {
                let name = z.string(&at(&path, Seg::Key("name")), col.get("name"), Some(1), Some(200));
                let ty = z.one_of(&at(&path, Seg::Key("type")), col.get("type"), &IMPORT_TYPES);
                if let (Some(name), Some(ty)) = (name, ty) {
                    columns.push(ImportColumn { name, ty });
                }
            }
        }
    }

    let mut rows = Vec::new();
    if let Some(items) = z.array(&key("rows"), obj.get("rows"), None, Some(100_000)) {
        for (i, item) in items.iter().enumerate() {
            let path = at(&key("rows"), Seg::Index(i));
            if let Some(cells) = z.array(&path, Some(item), None, None) {
                for (j, cell) in cells.iter().enumerate() {
                    z.scalar(&at(&path, Seg::Index(j)), cell);
                }
                rows.push(cells.clone());
            }
        }
    }
    z.finish()?;

    let req = ImportRequest {
        table_name: table_name.unwrap_or_default(),
        create_table: create_table.unwrap_or_default(),
        if_exists: IfExists::parse(&if_exists.unwrap_or_default()),
        columns,
        rows,
    };
    Ok((connection_id.unwrap_or_default(), req))
}

async fn import_data(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let (connection_id, req) = parse_import(&body)?;

    let database = body.get("database").and_then(Value::as_str).map(str::to_owned);
    let Ok(conn) = resolve_in(&state, &connection_id, &user.id, database).await else {
        return Ok(type_error(404, "Connexion introuvable ou non autorisée."));
    };
    let driver = conn.driver();
    if !driver.support().import_wizard {
        return Ok(type_error(400, &format!("Import non supporté pour {}.", driver.label())));
    }

    Ok(sse_response(move |tx| async move {
        let on_progress = |p: Value| tx.send("progress", p);
        let outcome = async {
            let pool = pool_of(&state, &conn).await?;
            if driver == DbDriver::Mongodb {
                let runner = mongo::EngineMongo { pool: pool.as_ref(), target: conn.target() };
                mongo::execute_import_mongo(&runner, &req, &on_progress).await
            } else {
                import::execute_import(pool.as_ref(), driver, &req, &on_progress).await
            }
        }
        .await;
        if let Err(err) = outcome {
            log::warn!("Import failed: {err}");
            tx.send("error", json!({ "message": import::event_message(&err) }));
        }
    }))
}

// ── POST /sync ───────────────────────────────

struct SyncRequest {
    source_id: String,
    target_id: String,
    /// The database of each side (the explorer's drag and drop); none: the connection's.
    source_db: Option<String>,
    target_db: Option<String>,
    tables: Vec<TableMapping>,
    options: SyncOptions,
}

fn optional_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn parse_sync(body: &Value) -> Result<SyncRequest, ApiError> {
    let mut z = Zod::new();
    let root: &[Seg] = &[];
    let Some(obj) = z.object(root, Some(body)) else {
        z.finish()?;
        unreachable!();
    };
    let key = |k: &'static str| vec![Seg::Key(k)];
    let source_id = z.uuid(&key("sourceConnectionId"), obj.get("sourceConnectionId"));
    let target_id = z.uuid(&key("targetConnectionId"), obj.get("targetConnectionId"));
    let mut tables = Vec::new();
    if let Some(items) = z.array(&key("tables"), obj.get("tables"), Some(1), Some(500)) {
        for (i, item) in items.iter().enumerate() {
            let path = at(&key("tables"), Seg::Index(i));
            if let Some(t) = z.object(&path, Some(item)) {
                let source = z.string(&at(&path, Seg::Key("source")), t.get("source"), Some(1), None);
                let target = z.string(&at(&path, Seg::Key("target")), t.get("target"), Some(1), None);
                if let (Some(source), Some(target)) = (source, target) {
                    tables.push(TableMapping { source, target });
                }
            }
        }
    }
    let include_constraints = z.boolean_or(&key("includeConstraints"), obj.get("includeConstraints"), false);
    let include_data = z.boolean_or(&key("includeData"), obj.get("includeData"), true);
    z.finish()?;
    Ok(SyncRequest {
        source_id: source_id.unwrap_or_default(),
        target_id: target_id.unwrap_or_default(),
        source_db: optional_str(obj.get("sourceDatabase")),
        target_db: optional_str(obj.get("targetDatabase")),
        tables,
        options: SyncOptions {
            include_constraints: include_constraints.unwrap_or(false),
            include_data: include_data.unwrap_or(true),
        },
    })
}

async fn sync_data(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> Result<Response, ApiError> {
    let req = parse_sync(&body)?;

    let Ok(source) = resolve_in(&state, &req.source_id, &user.id, req.source_db.clone()).await else {
        return Ok(type_error(404, "Source connection not found."));
    };
    let Ok(target) = resolve_in(&state, &req.target_id, &user.id, req.target_db.clone()).await else {
        return Ok(type_error(404, "Target connection not found."));
    };
    let unsupported = [source.driver(), target.driver()].into_iter().find(|d: &DbDriver| !d.support().sync);
    if let Some(d) = unsupported {
        return Ok(type_error(400, &format!("Synchronisation non supportée pour {}.", d.label())));
    }
    let same_database = req.source_id == req.target_id && source.target() == target.target();
    if same_database && req.tables.iter().any(|t| t.source == t.target) {
        return Ok(type_error(400, "La source et la cible désignent la même table."));
    }

    Ok(sse_response(move |tx| async move {
        let pools = async { Ok::<_, dblumi_engine::dblumi_driver::DriverError>((pool_of(&state, &source).await?, pool_of(&state, &target).await?)) }.await;
        let (source_pool, target_pool) = match pools {
            Ok(p) => p,
            Err(err) => {
                log::warn!("Sync failed: {err}");
                tx.send("error", json!({ "message": err.message_or("") }));
                return;
            }
        };
        let on_progress = |p: Value| tx.send("progress", p);
        sync::execute_sync(
            source_pool.as_ref(),
            source.driver(),
            target_pool.as_ref(),
            target.driver(),
            &req.tables,
            req.options,
            &on_progress,
        )
        .await;
    }))
}
