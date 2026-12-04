//! `/api/v1/api-collections/{id}/...`: the routes of a collection.

use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult},
    decide::{Access, ConnectionAccess},
    params,
    time::now_iso,
    validate::JsonBody,
    ApiError, AppState,
};
use dblumi_engine::{
    catalog::{self, ConnectionRow},
    dblumi_driver::DbDriver,
    CatalogError,
};
use serde_json::{json, Value};

use crate::{
    personal,
    send::{self, Context},
    spec::{self, Scope, Secrets},
    store::{self, Environment, Folder, HistoryEntry, Request},
};

type ApiResult<T> = Result<T, ApiError>;

pub fn router() -> Router<AppState> {
    const BASE: &str = "/api/v1/api-collections/{id}";
    Router::new()
        .route("/api/v1/api-collections/fetch-spec", post(crate::openapi::fetch_spec))
        .route(BASE, get(read))
        .route(&format!("{BASE}/spec"), put(put_spec))
        .route(&format!("{BASE}/folders"), post(create_folder))
        .route(&format!("{BASE}/folders/{{folder_id}}"), put(update_folder).delete(delete_folder))
        .route(&format!("{BASE}/requests"), post(create_request).layer(axum::extract::DefaultBodyLimit::max(send::MAX_JSON_BODY)))
        .route(
            &format!("{BASE}/requests/{{request_id}}"),
            put(update_request).delete(delete_request).layer(axum::extract::DefaultBodyLimit::max(send::MAX_JSON_BODY)),
        )
        .route(&format!("{BASE}/environments"), post(create_environment))
        .route(&format!("{BASE}/environments/{{env_id}}"), put(update_environment).delete(delete_environment))
        .route(&format!("{BASE}/send"), post(send_request).layer(axum::extract::DefaultBodyLimit::max(send::MAX_JSON_BODY)))
        .route(&format!("{BASE}/history"), get(history).delete(clear_history))
        .route(&format!("{BASE}/import"), post(import))
        .route(&format!("{BASE}/generate"), post(crate::generate::generate))
        .route(&format!("{BASE}/datasets"), get(crate::datasets::list).post(crate::datasets::create))
        .route(
            &format!("{BASE}/datasets/{{dataset_id}}"),
            get(crate::datasets::read).put(crate::datasets::update).delete(crate::datasets::delete),
        )
        .route(&format!("{BASE}/run"), post(crate::run::run))
        .route(&format!("{BASE}/personal-vars"), get(crate::personal::get).put(crate::personal::put))
}

pub const NOT_FOUND: &str = "Collection introuvable.";
pub const READ_ONLY_SEND: &str = "Lecture seule : seules les requêtes GET, HEAD et OPTIONS sont permises.";
pub const READ_ONLY: &str = "Lecture seule : cette collection ne peut pas être modifiée.";

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

/// What a user may do in a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Read,
    Write,
}

/// The user's level in a collection; `None`: they do not see it (a
/// restricted grant counts as none, a collection has no tables).
pub fn level_of(access: &ConnectionAccess) -> Option<Level> {
    if access.full() || access.connection_level() >= Access::Write {
        Some(Level::Write)
    } else if access.connection_level() >= Access::Read {
        Some(Level::Read)
    } else {
        None
    }
}

/// Reading only sends the methods that change nothing.
pub fn may_send(level: Level, method: &str) -> bool {
    level == Level::Write || matches!(method, "GET" | "HEAD" | "OPTIONS")
}

pub struct Collection {
    pub row: ConnectionRow,
    pub level: Level,
}

impl Collection {
    pub fn id(&self) -> &str {
        &self.row.id
    }

    pub fn base_url(&self) -> Option<String> {
        self.row.host.clone().filter(|h| !h.trim().is_empty())
    }

    pub(crate) fn require_write(&self) -> ApiResult<()> {
        if self.level == Level::Write {
            Ok(())
        } else {
            Err(ApiError::new(403, READ_ONLY))
        }
    }
}

/// The collection `id` as the user may use it, else 404.
pub async fn open(state: &AppState, user: &AuthUser, id: &str) -> ApiResult<Collection> {
    open_for(state, &user.id, id).await
}

/// The collection `id` as user `user_id` may use it, else 404.
pub async fn open_for(state: &AppState, user_id: &str, id: &str) -> ApiResult<Collection> {
    let (row, access) = match catalog::get_accessible(state, id, user_id).await {
        Ok(found) => found,
        Err(CatalogError::Connection(_)) => return Err(ApiError::new(404, NOT_FOUND)),
        Err(CatalogError::Api(e)) => return Err(e),
    };
    match level_of(&access) {
        Some(level) if row.driver() == DbDriver::Http => Ok(Collection { row, level }),
        _ => Err(ApiError::new(404, NOT_FOUND)),
    }
}

fn secrets(state: &AppState) -> Secrets<'_> {
    Secrets { key: &state.config.encryption_key }
}

fn sort_order(body: &Value) -> Option<i64> {
    body.get("sortOrder").and_then(Value::as_f64).map(|n| n as i64)
}

/// `Some(None)`: the key is `null` (the root); `None`: absent.
fn optional_id(body: &Value, key: &str) -> ApiResult<Option<Option<String>>> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.trim().to_string()))),
        Some(_) => Err(bad(format!("{key} : identifiant attendu."))),
    }
}

fn not_found(what: &str) -> ApiError {
    ApiError::new(404, format!("{what} introuvable."))
}

// ── Collection ──

async fn read(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let coll = open(&state, &user, &id).await?;
    let cid = id.clone();
    let (spec, folders, requests, environments) = state
        .db
        .call(move |c| {
            Ok((store::collection_spec(c, &cid)?, store::folders(c, &cid)?, store::requests(c, &cid)?, store::environments(c, &cid)?))
        })
        .await?;
    let spec = spec::scope_spec(&spec, Scope::Collection, Some(&spec), &secrets(&state));
    Ok(Json(json!({
        "collection": {
            "id": coll.id(),
            "name": coll.row.name,
            "baseUrl": coll.base_url(),
            "spec": spec::mask_scope(&spec),
        },
        "folders": folders.iter().map(Folder::to_json).collect::<Vec<_>>(),
        "requests": requests.iter().map(Request::to_json).collect::<Vec<_>>(),
        "environments": environments.iter().map(Environment::to_json).collect::<Vec<_>>(),
        "access": if coll.level == Level::Write { "write" } else { "read" },
    }))
    .into_response())
}

async fn put_spec(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let coll = open(&state, &user, &id).await?;
    coll.require_write()?;
    let key = state.config.encryption_key;
    let input = body.get("spec").cloned().unwrap_or(Value::Null);
    let spec = state
        .db
        .call(move |c| {
            let previous = store::collection_spec(c, &id)?;
            let spec = spec::scope_spec(&input, Scope::Collection, Some(&previous), &Secrets { key: &key });
            store::put_collection_spec(c, &id, &spec, &now_iso())?;
            Ok(spec)
        })
        .await?;
    Ok(Json(json!({ "spec": spec::mask_scope(&spec) })).into_response())
}

// ── Folders ──

/// `id` and its descendants.
fn subtree(folders: &[Folder], id: &str) -> HashSet<String> {
    let mut out = HashSet::from([id.to_string()]);
    loop {
        let before = out.len();
        for f in folders {
            if f.parent_id.as_ref().is_some_and(|p| out.contains(p)) {
                out.insert(f.id.clone());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

fn check_folder(c: &Conn, cid: &str, id: &Option<String>) -> SqlResult<bool> {
    match id {
        None => Ok(true),
        Some(id) => Ok(store::folder(c, cid, id)?.is_some()),
    }
}

enum Outcome<T> {
    Done(T),
    Err(ApiError),
}

async fn create_folder(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = spec::name(body.get("name")).map_err(bad)?;
    let parent_id = optional_id(&body, "parentId")?.flatten();
    let spec = spec::scope_spec(body.get("spec").unwrap_or(&Value::Null), Scope::Folder, None, &secrets(&state));
    let res = state
        .db
        .call(move |c| {
            if !check_folder(c, &id, &parent_id)? {
                return Ok(Outcome::Err(bad("Dossier parent introuvable.")));
            }
            let folder = Folder { id: uuid::Uuid::new_v4().to_string(), parent_id, name, spec, sort_order: store::next_order(c, "api_folders", &id)? };
            store::insert_folder(c, &id, &folder, &now_iso())?;
            Ok(Outcome::Done(folder))
        })
        .await?;
    match res {
        Outcome::Done(f) => Ok((StatusCode::CREATED, Json(json!({ "folder": f.to_json() }))).into_response()),
        Outcome::Err(e) => Err(e),
    }
}

async fn update_folder(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, folder_id)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = body.get("name").map(|n| spec::name(Some(n)).map_err(bad)).transpose()?;
    let parent = optional_id(&body, "parentId")?;
    let order = sort_order(&body);
    let spec = body.get("spec").map(|s| spec::scope_spec(s, Scope::Folder, None, &secrets(&state)));
    let res = state
        .db
        .call(move |c| {
            let all = store::folders(c, &id)?;
            let Some(mut folder) = all.iter().find(|f| f.id == folder_id).cloned() else {
                return Ok(Outcome::Err(not_found("Dossier")));
            };
            if let Some(parent) = parent {
                if let Some(p) = &parent {
                    if !all.iter().any(|f| &f.id == p) {
                        return Ok(Outcome::Err(bad("Dossier parent introuvable.")));
                    }
                    if subtree(&all, &folder_id).contains(p) {
                        return Ok(Outcome::Err(bad("Un dossier ne peut pas être rangé dans lui-même.")));
                    }
                }
                folder.parent_id = parent;
            }
            if let Some(n) = name {
                folder.name = n;
            }
            if let Some(o) = order {
                folder.sort_order = o;
            }
            if let Some(s) = spec {
                folder.spec = s;
            }
            c.execute(
                "UPDATE api_folders SET parent_id = ?, name = ?, spec = ?, sort_order = ?, updated_at = ? WHERE id = ? AND connection_id = ?",
                params![folder.parent_id.clone(), folder.name.as_str(), folder.spec.to_string(), folder.sort_order, now_iso(), folder_id.as_str(), id.as_str()],
            )?;
            Ok(Outcome::Done(folder))
        })
        .await?;
    match res {
        Outcome::Done(f) => Ok(Json(json!({ "folder": f.to_json() })).into_response()),
        Outcome::Err(e) => Err(e),
    }
}

async fn delete_folder(State(state): State<AppState>, user: AuthUser, Path((id, folder_id)): Path<(String, String)>) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let found = state
        .db
        .call(move |c| {
            c.transaction(|c| {
                let all = store::folders(c, &id)?;
                if !all.iter().any(|f| f.id == folder_id) {
                    return Ok(false);
                }
                for fid in subtree(&all, &folder_id) {
                    c.execute("DELETE FROM api_requests WHERE connection_id = ? AND folder_id = ?", params![id.as_str(), fid.as_str()])?;
                    c.execute("DELETE FROM api_folders WHERE connection_id = ? AND id = ?", params![id.as_str(), fid.as_str()])?;
                }
                Ok(true)
            })
        })
        .await?;
    if !found {
        return Err(not_found("Dossier"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ── Requests ──

async fn create_request(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = spec::name(body.get("name")).map_err(bad)?;
    let folder_id = optional_id(&body, "folderId")?.flatten();
    let spec = spec::request_spec(body.get("spec").unwrap_or(&Value::Null));
    let user_id = user.id.clone();
    let res = state
        .db
        .call(move |c| {
            if !check_folder(c, &id, &folder_id)? {
                return Ok(Outcome::Err(not_found("Dossier")));
            }
            let request = Request {
                id: uuid::Uuid::new_v4().to_string(),
                folder_id,
                name,
                method: spec["method"].as_str().unwrap_or("GET").to_string(),
                url: spec["url"].as_str().unwrap_or("").to_string(),
                spec,
                sort_order: store::next_order(c, "api_requests", &id)?,
                updated_at: now_iso(),
            };
            store::insert_request(c, &id, &request, &user_id)?;
            Ok(Outcome::Done(request))
        })
        .await?;
    match res {
        Outcome::Done(r) => Ok((StatusCode::CREATED, Json(json!({ "request": r.to_json() }))).into_response()),
        Outcome::Err(e) => Err(e),
    }
}

async fn update_request(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, request_id)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = body.get("name").map(|n| spec::name(Some(n)).map_err(bad)).transpose()?;
    let folder = optional_id(&body, "folderId")?;
    let order = sort_order(&body);
    let spec = body.get("spec").map(spec::request_spec);
    let res = state
        .db
        .call(move |c| {
            let Some(mut request) = store::request(c, &id, &request_id)? else {
                return Ok(Outcome::Err(not_found("Requête")));
            };
            if let Some(folder) = folder {
                if !check_folder(c, &id, &folder)? {
                    return Ok(Outcome::Err(not_found("Dossier")));
                }
                request.folder_id = folder;
            }
            if let Some(n) = name {
                request.name = n;
            }
            if let Some(o) = order {
                request.sort_order = o;
            }
            if let Some(s) = spec {
                request.method = s["method"].as_str().unwrap_or("GET").to_string();
                request.url = s["url"].as_str().unwrap_or("").to_string();
                request.spec = s;
            }
            request.updated_at = now_iso();
            c.execute(
                "UPDATE api_requests SET folder_id = ?, name = ?, method = ?, url = ?, spec = ?, sort_order = ?, updated_at = ? \
                 WHERE id = ? AND connection_id = ?",
                params![
                    request.folder_id.clone(),
                    request.name.as_str(),
                    request.method.as_str(),
                    request.url.as_str(),
                    request.spec.to_string(),
                    request.sort_order,
                    request.updated_at.as_str(),
                    request_id.as_str(),
                    id.as_str()
                ],
            )?;
            Ok(Outcome::Done(request))
        })
        .await?;
    match res {
        Outcome::Done(r) => Ok(Json(json!({ "request": r.to_json() })).into_response()),
        Outcome::Err(e) => Err(e),
    }
}

async fn delete_request(State(state): State<AppState>, user: AuthUser, Path((id, request_id)): Path<(String, String)>) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let n = state
        .db
        .call(move |c| c.execute("DELETE FROM api_requests WHERE connection_id = ? AND id = ?", params![id, request_id]))
        .await?;
    if n == 0 {
        return Err(not_found("Requête"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ── Environments ──

async fn create_environment(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = spec::name(body.get("name")).map_err(bad)?;
    let variables = spec::vars(body.get("variables"), true, None, &secrets(&state));
    let env = state
        .db
        .call(move |c| {
            let env = Environment { id: uuid::Uuid::new_v4().to_string(), name, variables, sort_order: store::next_order(c, "api_environments", &id)? };
            store::insert_environment(c, &id, &env, &now_iso())?;
            Ok(env)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "environment": env.to_json() }))).into_response())
}

async fn update_environment(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, env_id)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = body.get("name").map(|n| spec::name(Some(n)).map_err(bad)).transpose()?;
    let order = sort_order(&body);
    let key = state.config.encryption_key;
    let env = state
        .db
        .call(move |c| {
            let Some(mut env) = store::environment(c, &id, &env_id)? else { return Ok(None) };
            if let Some(n) = name {
                env.name = n;
            }
            if let Some(o) = order {
                env.sort_order = o;
            }
            if let Some(v) = body.get("variables") {
                env.variables = spec::vars(Some(v), true, Some(&env.variables), &Secrets { key: &key });
            }
            c.execute(
                "UPDATE api_environments SET name = ?, variables = ?, sort_order = ?, updated_at = ? WHERE id = ? AND connection_id = ?",
                params![env.name.as_str(), env.variables.to_string(), env.sort_order, now_iso(), env_id.as_str(), id.as_str()],
            )?;
            Ok(Some(env))
        })
        .await?;
    match env {
        Some(e) => Ok(Json(json!({ "environment": e.to_json() })).into_response()),
        None => Err(not_found("Environnement")),
    }
}

async fn delete_environment(State(state): State<AppState>, user: AuthUser, Path((id, env_id)): Path<(String, String)>) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let n = state
        .db
        .call(move |c| {
            let n = c.execute("DELETE FROM api_environments WHERE connection_id = ? AND id = ?", params![id.as_str(), env_id.as_str()])?;
            c.execute("DELETE FROM api_personal_vars WHERE collection_id = ? AND environment_id = ?", params![id, env_id])?;
            Ok(n)
        })
        .await?;
    if n == 0 {
        return Err(not_found("Environnement"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ── Send ──

/// The folder `id` and its ancestors, nearest first.
pub(crate) fn folder_chain(folders: &[Folder], id: Option<&str>) -> Vec<Folder> {
    let by_id: HashMap<&str, &Folder> = folders.iter().map(|f| (f.id.as_str(), f)).collect();
    let mut out: Vec<Folder> = Vec::new();
    let mut next = id;
    while let Some(f) = next.and_then(|i| by_id.get(i)) {
        if out.iter().any(|o| o.id == f.id) {
            break;
        }
        out.push((*f).clone());
        next = f.parent_id.as_deref();
    }
    out
}

fn runtime_vars(v: Option<&Value>) -> Vec<(String, String)> {
    v.and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                }))
                .collect()
        })
        .unwrap_or_default()
}

async fn send_request(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let coll = open(&state, &user, &id).await?;
    let spec = spec::request_spec(body.get("spec").unwrap_or(&Value::Null));
    let method = spec["method"].as_str().unwrap_or("GET").to_string();
    if !may_send(coll.level, &method) {
        return Err(ApiError::new(403, READ_ONLY_SEND));
    }
    let request_id = body.get("requestId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let folder_id = body.get("folderId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let env_id = body.get("environmentId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let name = body.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

    let cid = id.clone();
    let rid = request_id.clone();
    let uid = user.id.clone();
    let (collection, folders, environment, stored_request, personal) = state
        .db
        .call(move |c| {
            let stored = match &rid {
                Some(r) => store::request(c, &cid, r)?,
                None => None,
            };
            let env = match &env_id {
                Some(e) => store::environment(c, &cid, e)?,
                None => None,
            };
            let personal = personal::overrides(c, &uid, &cid, env.as_ref().map(|e| e.id.as_str()))?;
            Ok((store::collection_spec(c, &cid)?, store::folders(c, &cid)?, env, stored, personal))
        })
        .await?;
    let folder_id = folder_id.or_else(|| stored_request.as_ref().and_then(|r| r.folder_id.clone()));
    let chain = folder_chain(&folders, folder_id.as_deref());
    let keys = secrets(&state);
    let mut secret_values = Vec::new();
    let collection_vars =
        spec::resolve_vars_with(collection.get("vars").unwrap_or(&Value::Null), &personal.collection, &keys, &mut secret_values);
    let folder_vars: Vec<Vec<(String, String)>> = chain
        .iter()
        .map(|f| spec::resolve_vars(f.spec.get("vars").unwrap_or(&Value::Null), &keys, &mut secret_values))
        .collect();
    let env_vars = environment
        .as_ref()
        .map(|e| spec::resolve_vars_with(&e.variables, &personal.environment, &keys, &mut secret_values))
        .unwrap_or_default();
    let base_url = coll.base_url();
    let vars = send::build_vars(base_url.as_deref(), &collection_vars, &folder_vars, &env_vars, &spec["vars"]["pre"], &runtime_vars(body.get("runtimeVars")));
    let ctx = Context {
        options: coll.row.options.clone(),
        collection: spec::scope_spec(&collection, Scope::Collection, Some(&collection), &keys),
        folders: chain.iter().map(|f| f.spec.clone()).collect(),
        vars,
        secrets: secret_values,
    };
    let prepared = send::prepare(&spec, &ctx);
    let outcome = send::execute(&prepared).await;

    let entry = HistoryEntry {
        request_id,
        name: name.or_else(|| stored_request.map(|r| r.name)).unwrap_or_default(),
        method: prepared.method.clone(),
        url: prepared.masked_url(),
        status: outcome.status.map(i64::from),
        error: outcome.error.clone(),
        duration_ms: outcome.duration_ms as i64,
        size_bytes: outcome.size_bytes as i64,
    };
    let user_id = user.id.clone();
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    if let Err(e) = state.db.call(move |c| store::add_history(c, &user_id, &id, &entry, &at)).await {
        log::warn!("API history not recorded: {e:?}");
    }
    Ok(Json(outcome.response).into_response())
}

// ── History ──

#[derive(serde::Deserialize, Default)]
struct HistoryQuery {
    limit: Option<String>,
}

async fn history(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, Query(q): Query<HistoryQuery>) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    let limit = q.limit.and_then(|l| l.trim().parse::<i64>().ok()).unwrap_or(100).clamp(1, store::HISTORY_LIMIT);
    let user_id = user.id.clone();
    let rows = state.db.call(move |c| store::history(c, &user_id, &id, limit)).await?;
    Ok(Json(json!({ "history": rows })).into_response())
}

async fn clear_history(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    let user_id = user.id.clone();
    state
        .db
        .call(move |c| c.execute("DELETE FROM api_history WHERE user_id = ? AND connection_id = ?", params![user_id, id]))
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ── Import ──

/// An imported name: trimmed, cut at 200 characters, `fallback` when empty.
fn import_name(v: Option<&Value>, fallback: &str) -> String {
    let n: String = v.and_then(Value::as_str).map(str::trim).unwrap_or("").chars().take(200).collect();
    let n = n.trim().to_string();
    if n.is_empty() {
        fallback.to_string()
    } else {
        n
    }
}

fn ref_of(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn list(body: &Value, key: &str) -> Vec<Value> {
    body.get(key).and_then(Value::as_array).map(|a| a.iter().filter(|x| x.is_object()).cloned().collect()).unwrap_or_default()
}

async fn import(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    if !body.is_object() {
        return Err(bad("Un objet JSON est attendu."));
    }
    let keys = secrets(&state);
    let collection_spec = body.get("spec").filter(|s| s.is_object()).map(|s| spec::scope_spec(s, Scope::Collection, None, &keys));

    let folders_in = list(&body, "folders");
    let refs: HashMap<String, String> = folders_in
        .iter()
        .filter_map(|f| ref_of(f.get("ref")))
        .map(|r| (r, uuid::Uuid::new_v4().to_string()))
        .collect();
    let folders: Vec<Folder> = folders_in
        .iter()
        .map(|f| Folder {
            id: ref_of(f.get("ref")).and_then(|r| refs.get(&r).cloned()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            parent_id: ref_of(f.get("parentRef")).and_then(|r| refs.get(&r).cloned()),
            name: import_name(f.get("name"), "Dossier"),
            spec: spec::scope_spec(f.get("spec").unwrap_or(&Value::Null), Scope::Folder, None, &keys),
            sort_order: 0,
        })
        .collect();
    let now = now_iso();
    let requests: Vec<Request> = list(&body, "requests")
        .iter()
        .map(|r| {
            let spec = spec::request_spec(r.get("spec").unwrap_or(&Value::Null));
            Request {
                id: uuid::Uuid::new_v4().to_string(),
                folder_id: ref_of(r.get("folderRef")).and_then(|f| refs.get(&f).cloned()),
                name: import_name(r.get("name"), "Requête"),
                method: spec["method"].as_str().unwrap_or("GET").to_string(),
                url: spec["url"].as_str().unwrap_or("").to_string(),
                spec,
                sort_order: 0,
                updated_at: now.clone(),
            }
        })
        .collect();
    let environments: Vec<Environment> = list(&body, "environments")
        .iter()
        .map(|e| Environment {
            id: uuid::Uuid::new_v4().to_string(),
            name: import_name(e.get("name"), "Environnement"),
            variables: spec::vars(e.get("variables"), true, None, &keys),
            sort_order: 0,
        })
        .collect();
    let counts = json!({ "folders": folders.len(), "requests": requests.len(), "environments": environments.len() });
    let user_id = user.id.clone();
    state
        .db
        .call(move |c| {
            c.transaction(|c| {
                if let Some(s) = &collection_spec {
                    store::put_collection_spec(c, &id, s, &now)?;
                }
                let first = store::next_order(c, "api_folders", &id)?;
                for (i, f) in folders.into_iter().enumerate() {
                    store::insert_folder(c, &id, &Folder { sort_order: first + i as i64, ..f }, &now)?;
                }
                let first = store::next_order(c, "api_requests", &id)?;
                for (i, r) in requests.into_iter().enumerate() {
                    store::insert_request(c, &id, &Request { sort_order: first + i as i64, ..r }, &user_id)?;
                }
                let first = store::next_order(c, "api_environments", &id)?;
                for (i, e) in environments.into_iter().enumerate() {
                    store::insert_environment(c, &id, &Environment { sort_order: first + i as i64, ..e }, &now)?;
                }
                Ok(())
            })
        })
        .await?;
    Ok(Json(counts).into_response())
}

/// The names of the variables of the collection and of its environments,
/// for the AI context (never their values).
pub(crate) fn variable_names(collection: &Value, environments: &[Environment]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let all = collection.get("vars").and_then(Value::as_array).into_iter().flatten().chain(
        environments.iter().flat_map(|e| e.variables.as_array().into_iter().flatten()),
    );
    for v in all {
        if let Some(n) = v.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()) {
            if !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use dblumi_base::decide::{Grant, Principal};

    fn access(owner: bool, levels: &[Access]) -> ConnectionAccess {
        ConnectionAccess {
            owner,
            principal: Principal::default(),
            grants: levels
                .iter()
                .map(|a| Grant { group_id: "g".into(), database: String::new(), schema: String::new(), table: String::new(), access: *a })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn levels_follow_the_grants() {
        assert_eq!(level_of(&access(true, &[])), Some(Level::Write));
        assert_eq!(level_of(&access(false, &[Access::Write])), Some(Level::Write));
        assert_eq!(level_of(&access(false, &[Access::Ddl])), Some(Level::Write));
        assert_eq!(level_of(&access(false, &[Access::Read])), Some(Level::Read));
        assert_eq!(level_of(&access(false, &[Access::Restricted])), None);
        assert_eq!(level_of(&access(false, &[])), None);
    }

    #[test]
    fn reading_sends_only_safe_methods() {
        for m in ["GET", "HEAD", "OPTIONS"] {
            assert!(may_send(Level::Read, m));
        }
        for m in ["POST", "PUT", "PATCH", "DELETE"] {
            assert!(!may_send(Level::Read, m));
            assert!(may_send(Level::Write, m));
        }
    }

    #[test]
    fn folder_trees() {
        let f = |id: &str, parent: Option<&str>| Folder { id: id.into(), parent_id: parent.map(Into::into), name: id.into(), spec: json!({}), sort_order: 0 };
        let all = vec![f("a", None), f("b", Some("a")), f("c", Some("b")), f("d", None)];
        assert_eq!(subtree(&all, "a"), HashSet::from(["a".to_string(), "b".into(), "c".into()]));
        assert_eq!(folder_chain(&all, Some("c")).iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        assert!(folder_chain(&all, None).is_empty());
    }
}
