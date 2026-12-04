//! The `api_*` rows of a collection.

use dblumi_base::{
    db::{Conn, SqlResult, Statement},
    params,
};
use serde_json::{json, Value};

use crate::spec;

fn parse(text: &str, default: Value) -> Value {
    serde_json::from_str(text).unwrap_or(default)
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub spec: Value,
    pub sort_order: i64,
}

impl Folder {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "parentId": self.parent_id,
            "name": self.name,
            "spec": spec::mask_scope(&self.spec),
            "sortOrder": self.sort_order,
        })
    }
}

fn read_folder(s: &Statement) -> SqlResult<Folder> {
    Ok(Folder {
        id: s.read(0)?,
        parent_id: s.read(1)?,
        name: s.read(2)?,
        spec: parse(&s.read::<String, _>(3)?, json!({})),
        sort_order: s.read(4)?,
    })
}

const SELECT_FOLDER: &str = "SELECT id, parent_id, name, spec, sort_order FROM api_folders";

pub fn folders(c: &Conn, cid: &str) -> SqlResult<Vec<Folder>> {
    c.query_all(&format!("{SELECT_FOLDER} WHERE connection_id = ? ORDER BY sort_order, name, id"), params![cid], read_folder)
}

pub fn folder(c: &Conn, cid: &str, id: &str) -> SqlResult<Option<Folder>> {
    c.query_opt(&format!("{SELECT_FOLDER} WHERE connection_id = ? AND id = ?"), params![cid, id], read_folder)
}

#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub folder_id: Option<String>,
    pub name: String,
    pub method: String,
    pub url: String,
    pub spec: Value,
    pub sort_order: i64,
    pub updated_at: String,
}

impl Request {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "folderId": self.folder_id,
            "name": self.name,
            "method": self.method,
            "url": self.url,
            "spec": self.spec,
            "sortOrder": self.sort_order,
            "updatedAt": self.updated_at,
        })
    }
}

fn read_request(s: &Statement) -> SqlResult<Request> {
    Ok(Request {
        id: s.read(0)?,
        folder_id: s.read(1)?,
        name: s.read(2)?,
        method: s.read(3)?,
        url: s.read(4)?,
        spec: spec::request_spec(&parse(&s.read::<String, _>(5)?, json!({}))),
        sort_order: s.read(6)?,
        updated_at: s.read(7)?,
    })
}

const SELECT_REQUEST: &str = "SELECT id, folder_id, name, method, url, spec, sort_order, updated_at FROM api_requests";

pub fn requests(c: &Conn, cid: &str) -> SqlResult<Vec<Request>> {
    c.query_all(&format!("{SELECT_REQUEST} WHERE connection_id = ? ORDER BY sort_order, name, id"), params![cid], read_request)
}

pub fn request(c: &Conn, cid: &str, id: &str) -> SqlResult<Option<Request>> {
    c.query_opt(&format!("{SELECT_REQUEST} WHERE connection_id = ? AND id = ?"), params![cid, id], read_request)
}

#[derive(Clone, Debug)]
pub struct Environment {
    pub id: String,
    pub name: String,
    /// As stored: secrets encrypted.
    pub variables: Value,
    pub sort_order: i64,
}

impl Environment {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "variables": spec::mask_vars(&self.variables),
            "sortOrder": self.sort_order,
        })
    }
}

fn read_environment(s: &Statement) -> SqlResult<Environment> {
    Ok(Environment {
        id: s.read(0)?,
        name: s.read(1)?,
        variables: parse(&s.read::<String, _>(2)?, json!([])),
        sort_order: s.read(3)?,
    })
}

const SELECT_ENVIRONMENT: &str = "SELECT id, name, variables, sort_order FROM api_environments";

pub fn environments(c: &Conn, cid: &str) -> SqlResult<Vec<Environment>> {
    c.query_all(&format!("{SELECT_ENVIRONMENT} WHERE connection_id = ? ORDER BY sort_order, name, id"), params![cid], read_environment)
}

pub fn environment(c: &Conn, cid: &str, id: &str) -> SqlResult<Option<Environment>> {
    c.query_opt(&format!("{SELECT_ENVIRONMENT} WHERE connection_id = ? AND id = ?"), params![cid, id], read_environment)
}

/// The stored collection spec (`{}` when never saved).
pub fn collection_spec(c: &Conn, cid: &str) -> SqlResult<Value> {
    Ok(c.query_opt("SELECT spec FROM api_collections WHERE connection_id = ?", params![cid], |s| s.read::<String, _>(0))?
        .map(|t| parse(&t, json!({})))
        .unwrap_or_else(|| json!({})))
}

pub fn put_collection_spec(c: &Conn, cid: &str, spec: &Value, now: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO api_collections (connection_id, spec, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT (connection_id) DO UPDATE SET spec = excluded.spec, updated_at = excluded.updated_at",
        params![cid, spec.to_string(), now],
    )?;
    Ok(())
}

/// The next `sort_order` of a table's rows in a collection.
pub fn next_order(c: &Conn, table: &str, cid: &str) -> SqlResult<i64> {
    Ok(c.query_opt(&format!("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM {table} WHERE connection_id = ?"), params![cid], |s| s.read(0))?
        .unwrap_or(0))
}

pub fn insert_folder(c: &Conn, cid: &str, f: &Folder, now: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO api_folders (id, connection_id, parent_id, name, spec, sort_order, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![f.id.as_str(), cid, f.parent_id.clone(), f.name.as_str(), f.spec.to_string(), f.sort_order, now, now],
    )?;
    Ok(())
}

pub fn insert_request(c: &Conn, cid: &str, r: &Request, user_id: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO api_requests (id, connection_id, folder_id, name, method, url, spec, sort_order, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            r.id.as_str(),
            cid,
            r.folder_id.clone(),
            r.name.as_str(),
            r.method.as_str(),
            r.url.as_str(),
            r.spec.to_string(),
            r.sort_order,
            user_id,
            r.updated_at.as_str(),
            r.updated_at.as_str()
        ],
    )?;
    Ok(())
}

pub fn insert_environment(c: &Conn, cid: &str, e: &Environment, now: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO api_environments (id, connection_id, name, variables, sort_order, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![e.id.as_str(), cid, e.name.as_str(), e.variables.to_string(), e.sort_order, now, now],
    )?;
    Ok(())
}

/// History entries kept per user and collection.
pub const HISTORY_LIMIT: i64 = 500;

pub struct HistoryEntry {
    pub request_id: Option<String>,
    pub name: String,
    pub method: String,
    pub url: String,
    pub status: Option<i64>,
    pub error: Option<String>,
    pub duration_ms: i64,
    pub size_bytes: i64,
}

/// Records `e`, then forgets the entries beyond [`HISTORY_LIMIT`].
pub fn add_history(c: &Conn, user_id: &str, cid: &str, e: &HistoryEntry, at: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO api_history (id, user_id, connection_id, request_id, name, method, url, status, error, duration_ms, size_bytes, at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            uuid::Uuid::new_v4().to_string(),
            user_id,
            cid,
            e.request_id.clone(),
            e.name.as_str(),
            e.method.as_str(),
            e.url.as_str(),
            e.status,
            e.error.clone(),
            e.duration_ms,
            e.size_bytes,
            at
        ],
    )?;
    c.execute(
        "DELETE FROM api_history WHERE user_id = ? AND connection_id = ? AND id NOT IN \
         (SELECT id FROM api_history WHERE user_id = ? AND connection_id = ? ORDER BY at DESC, id DESC LIMIT ?)",
        params![user_id, cid, user_id, cid, HISTORY_LIMIT],
    )?;
    Ok(())
}

pub fn history(c: &Conn, user_id: &str, cid: &str, limit: i64) -> SqlResult<Vec<Value>> {
    c.query_all(
        "SELECT id, request_id, name, method, url, status, error, duration_ms, size_bytes, at FROM api_history \
         WHERE user_id = ? AND connection_id = ? ORDER BY at DESC, id DESC LIMIT ?",
        params![user_id, cid, limit],
        |s| {
            Ok(json!({
                "id": s.read::<String, _>(0)?,
                "requestId": s.read::<Option<String>, _>(1)?,
                "name": s.read::<Option<String>, _>(2)?.unwrap_or_default(),
                "method": s.read::<String, _>(3)?,
                "url": s.read::<String, _>(4)?,
                "status": s.read::<Option<i64>, _>(5)?,
                "error": s.read::<Option<String>, _>(6)?,
                "durationMs": s.read::<i64, _>(7)?,
                "sizeBytes": s.read::<i64, _>(8)?,
                "at": s.read::<String, _>(9)?,
            }))
        },
    )
}
