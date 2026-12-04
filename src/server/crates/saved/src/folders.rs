//! Folders to file the connections of the explorer, under
//! `/api/v1/connection-folders`: nested, with a colour and a pictogram. Each
//! person has their own; the shared ones, kept by those who manage
//! connections, file a connection the same way for everyone, unless someone
//! filed it in a folder of their own.

use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult, Statement, Value as SqlValue},
    decide::{self, MANAGE_CONNECTIONS},
    error::ApiResult,
    params, time,
    validate::JsonBody,
    ApiError, AppState,
};
use serde_json::{json, Map, Value};

use crate::validate::{path, Field, Presence, Str, Zod};

pub const NOT_FOUND: &str = "Dossier introuvable.";
const FORBIDDEN: &str = "Les dossiers partagés sont gérés par ceux qui gèrent les connexions.";

/// The palette's colours, as insights names them.
pub const COLORS: &[&str] = &[
    "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue", "indigo",
    "violet", "purple", "pink", "rose",
];

/// A pictogram: a lucide name, `emoji:…` or `img:…` (a small image kept as a `data:` address).
const ICON_MAX: usize = 200_000;

pub struct FolderRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub sort_order: i64,
    pub shared: bool,
}

const COLUMNS: &str = "id, parent_id, name, color, icon, sort_order";

/// Where a kind of folder lives: its table, and the filter on its owner.
fn table(shared: bool) -> (&'static str, &'static str) {
    if shared {
        ("shared_connection_folders", "(? IS NOT NULL)")
    } else {
        ("connection_folders", "user_id = ?")
    }
}

impl FolderRow {
    fn from_row(s: &Statement, shared: bool) -> SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            parent_id: s.read(1)?,
            name: s.read(2)?,
            color: s.read(3)?,
            icon: s.read(4)?,
            sort_order: s.read(5)?,
            shared,
        })
    }

    fn view(&self) -> Value {
        json!({
            "id": self.id,
            "parentId": self.parent_id,
            "name": self.name,
            "color": self.color,
            "icon": self.icon,
            "sortOrder": self.sort_order,
            "shared": self.shared,
        })
    }
}

fn list_rows(c: &Conn, user_id: &str, shared: bool) -> SqlResult<Vec<FolderRow>> {
    let (t, owner) = table(shared);
    c.query_all(&format!("SELECT {COLUMNS} FROM {t} WHERE {owner} ORDER BY sort_order, name"), params![user_id], |s| {
        FolderRow::from_row(s, shared)
    })
}

/// One of the person's folders, or a shared one.
fn find(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<FolderRow>> {
    for shared in [false, true] {
        let (t, owner) = table(shared);
        let row = c.query_opt(&format!("SELECT {COLUMNS} FROM {t} WHERE id = ? AND {owner}"), params![id, user_id], |s| {
            FolderRow::from_row(s, shared)
        })?;
        if row.is_some() {
            return Ok(row);
        }
    }
    Ok(None)
}

fn may_share(user: &AuthUser) -> bool {
    user.has(MANAGE_CONNECTIONS)
}

/// Whether `folder` is `ancestor` or lies inside it: a folder can't move into itself.
fn within(rows: &[FolderRow], folder: &str, ancestor: &str) -> bool {
    let mut current = Some(folder.to_owned());
    // Bounded: a cycle already in the catalog must not hang the request.
    for _ in 0..=rows.len() {
        let Some(id) = current else { return false };
        if id == ancestor {
            return true;
        }
        current = rows.iter().find(|r| r.id == id).and_then(|r| r.parent_id.clone());
    }
    true
}

struct FolderBody {
    name: Field<String>,
    parent_id: Field<String>,
    color: Field<String>,
    icon: Field<String>,
    shared: bool,
}

fn parse_body(body: &Value, partial: bool) -> ApiResult<FolderBody> {
    let mut z = Zod::default();
    let Some(obj) = z.object(body, &[]) else { return Err(z.error()) };
    let required = if partial { Presence::Optional } else { Presence::Required };
    let name = z.string(obj.get("name"), path("name"), Str { min: Some(1), max: Some(120), uuid: false }, required);
    let parent_id =
        z.string(obj.get("parentId"), path("parentId"), Str { uuid: true, ..Str::default() }, Presence::NullableOptional);
    let color = z.string(obj.get("color"), path("color"), Str { max: Some(20), ..Str::default() }, Presence::NullableOptional);
    let icon = z.string(obj.get("icon"), path("icon"), Str { max: Some(ICON_MAX), ..Str::default() }, Presence::NullableOptional);
    z.finish()?;
    let shared = match obj.get("shared") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(ApiError::new(400, "« shared » doit valoir true ou false.")),
    };
    let body = FolderBody {
        name: name.unwrap_or(Field::Absent),
        parent_id: parent_id.unwrap_or(Field::Absent),
        color: color.unwrap_or(Field::Absent),
        icon: icon.unwrap_or(Field::Absent),
        shared,
    };
    if let Field::Val(c) = &body.color {
        if !COLORS.contains(&c.as_str()) {
            return Err(ApiError::new(400, "Couleur inconnue."));
        }
    }
    if let Field::Val(n) = &body.name {
        if n.trim().is_empty() {
            return Err(ApiError::new(400, "Le nom du dossier est vide."));
        }
    }
    Ok(body)
}

fn opt(f: &Field<String>) -> Option<String> {
    match f {
        Field::Val(v) => Some(v.clone()),
        Field::Absent | Field::Null => None,
    }
}

/// The person's folders, the shared ones that lead to a connection they see
/// (all of them for those who manage connections), and where each connection
/// is filed: in their own folder, else in its shared one.
pub async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let manager = may_share(&user);
    let (mut folders, items) = state
        .db
        .call(move |c| {
            let mut folders = list_rows(c, &user.id, false)?;
            let mut shared = list_rows(c, &user.id, true)?;
            let visible: HashSet<String> = decide::visible_connection_ids(c, &user.principal)?.into_iter().collect();
            let mut items: Vec<(String, String)> = c
                .query_all("SELECT connection_id, folder_id FROM shared_connection_folder_items", &[], |s| {
                    Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?))
                })?
                .into_iter()
                .filter(|(conn, _)| visible.contains(conn))
                .collect();
            if !manager {
                let mut keep = HashSet::new();
                for (_, folder) in &items {
                    let mut current = Some(folder.clone());
                    while let Some(id) = current {
                        if !keep.insert(id.clone()) {
                            break;
                        }
                        current = shared.iter().find(|r| r.id == id).and_then(|r| r.parent_id.clone());
                    }
                }
                shared.retain(|r| keep.contains(&r.id));
            }
            folders.append(&mut shared);
            items.extend(c.query_all(
                "SELECT connection_id, folder_id FROM connection_folder_items WHERE user_id = ?",
                params![user.id.as_str()],
                |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?)),
            )?);
            Ok((folders, items))
        })
        .await?;
    folders.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    // Personal placements come last: they win.
    let items: Map<String, Value> = items.into_iter().map(|(c, f)| (c, Value::from(f))).collect();
    Ok(Json(json!({
        "folders": folders.iter().map(FolderRow::view).collect::<Vec<_>>(),
        "items": items,
    })))
}

/// A sub-folder is of its parent's kind; at the top, `shared` decides.
pub async fn create(user: AuthUser, State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let body = parse_body(&body, false)?;
    let manager = may_share(&user);
    let row = state
        .db
        .call(move |c| {
            let parent = opt(&body.parent_id);
            let shared = match &parent {
                Some(p) => match find(c, p, &user.id)? {
                    Some(f) => f.shared,
                    None => return Ok(Err(ApiError::new(404, NOT_FOUND))),
                },
                None => body.shared,
            };
            if shared && !manager {
                return Ok(Err(ApiError::new(403, FORBIDDEN)));
            }
            let rows = list_rows(c, &user.id, shared)?;
            let id = uuid::Uuid::new_v4().to_string();
            // Last among its siblings.
            let next = rows.iter().filter(|r| r.parent_id == parent).map(|r| r.sort_order + 1).max().unwrap_or(0);
            let name = opt(&body.name).unwrap_or_default();
            let (color, icon, now) = (opt(&body.color), opt(&body.icon), time::now_iso());
            if shared {
                c.execute(
                    "INSERT INTO shared_connection_folders (id, parent_id, name, color, icon, sort_order, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    params![id.as_str(), parent, name.trim(), color, icon, next, now],
                )?;
            } else {
                c.execute(
                    "INSERT INTO connection_folders (id, user_id, parent_id, name, color, icon, sort_order, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    params![id.as_str(), user.id.as_str(), parent, name.trim(), color, icon, next, now],
                )?;
            }
            Ok(find(c, &id, &user.id)?.ok_or_else(|| ApiError::new(404, NOT_FOUND)))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(json!({ "folder": row.view() }))).into_response())
}

pub async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let body = parse_body(&body, true)?;
    let manager = may_share(&user);
    let row = state
        .db
        .call(move |c| {
            c.transaction(|c| {
                let Some(folder) = find(c, &id, &user.id)? else {
                    return Ok(Err(ApiError::new(404, NOT_FOUND)));
                };
                if folder.shared && !manager {
                    return Ok(Err(ApiError::new(403, FORBIDDEN)));
                }
                if let Field::Val(parent) = &body.parent_id {
                    let rows = list_rows(c, &user.id, folder.shared)?;
                    if !rows.iter().any(|r| &r.id == parent) {
                        return Ok(Err(match find(c, parent, &user.id)? {
                            Some(_) => ApiError::new(400, "Un dossier partagé et un dossier personnel ne s’imbriquent pas."),
                            None => ApiError::new(404, NOT_FOUND),
                        }));
                    }
                    if within(&rows, parent, &id) {
                        return Ok(Err(ApiError::new(400, "Un dossier ne peut pas aller dans lui-même.")));
                    }
                }
                let mut sets: Vec<&str> = Vec::new();
                let mut values: Vec<SqlValue> = Vec::new();
                if let Field::Val(n) = &body.name {
                    sets.push("name = ?");
                    values.push(n.trim().into());
                }
                for (set, field) in [("parent_id = ?", &body.parent_id), ("color = ?", &body.color), ("icon = ?", &body.icon)] {
                    if !matches!(field, Field::Absent) {
                        sets.push(set);
                        values.push(opt(field).into());
                    }
                }
                if !sets.is_empty() {
                    let (t, owner) = table(folder.shared);
                    values.push(id.as_str().into());
                    values.push(user.id.as_str().into());
                    c.execute(&format!("UPDATE {t} SET {} WHERE id = ? AND {owner}", sets.join(", ")), &values)?;
                }
                Ok(find(c, &id, &user.id)?.ok_or_else(|| ApiError::new(404, NOT_FOUND)))
            })
        })
        .await??;
    Ok(Json(json!({ "folder": row.view() })))
}

/// The folder goes; what it held — connections and sub-folders — moves up to its parent.
pub async fn delete(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    let manager = may_share(&user);
    state
        .db
        .call(move |c| {
            c.transaction(|c| {
                let Some(folder) = find(c, &id, &user.id)? else {
                    return Ok(Err(ApiError::new(404, NOT_FOUND)));
                };
                if folder.shared && !manager {
                    return Ok(Err(ApiError::new(403, FORBIDDEN)));
                }
                if folder.shared {
                    c.execute(
                        "UPDATE shared_connection_folders SET parent_id = ? WHERE parent_id = ?",
                        params![folder.parent_id.clone(), id.as_str()],
                    )?;
                    match &folder.parent_id {
                        Some(parent) => c.execute(
                            "UPDATE shared_connection_folder_items SET folder_id = ? WHERE folder_id = ?",
                            params![parent.as_str(), id.as_str()],
                        )?,
                        None => c.execute("DELETE FROM shared_connection_folder_items WHERE folder_id = ?", params![id.as_str()])?,
                    };
                    c.execute("DELETE FROM shared_connection_folders WHERE id = ?", params![id.as_str()])?;
                    return Ok(Ok(()));
                }
                c.execute(
                    "UPDATE connection_folders SET parent_id = ? WHERE parent_id = ? AND user_id = ?",
                    params![folder.parent_id.clone(), id.as_str(), user.id.as_str()],
                )?;
                match &folder.parent_id {
                    Some(parent) => c.execute(
                        "UPDATE connection_folder_items SET folder_id = ? WHERE folder_id = ? AND user_id = ?",
                        params![parent.as_str(), id.as_str(), user.id.as_str()],
                    )?,
                    None => c.execute(
                        "DELETE FROM connection_folder_items WHERE folder_id = ? AND user_id = ?",
                        params![id.as_str(), user.id.as_str()],
                    )?,
                };
                c.execute("DELETE FROM connection_folders WHERE id = ? AND user_id = ?", params![id.as_str(), user.id.as_str()])?;
                Ok(Ok(()))
            })
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}

/// Files a connection in a folder. In a shared one, it is filed so for
/// everyone (the person's own filing goes); `folderId: null` takes it back to
/// the top — out of its shared folder too, for those who manage connections.
pub async fn place(
    user: AuthUser,
    State(state): State<AppState>,
    Path(connection_id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<StatusCode> {
    let mut z = Zod::default();
    let Some(obj) = z.object(&body, &[]) else { return Err(z.error()) };
    let folder = z.string(obj.get("folderId"), path("folderId"), Str { uuid: true, ..Str::default() }, Presence::Nullable);
    z.finish()?;
    let folder = folder.as_ref().and_then(opt);
    let manager = may_share(&user);
    state
        .db
        .call(move |c| {
            c.transaction(|c| {
                let exists = c.query_opt("SELECT id FROM connections WHERE id = ?", params![connection_id.as_str()], |_| Ok(()))?;
                if exists.is_none() {
                    return Ok(Err(ApiError::new(404, NOT_FOUND)));
                }
                let target = match &folder {
                    Some(f) => match find(c, f, &user.id)? {
                        Some(row) => Some(row),
                        None => return Ok(Err(ApiError::new(404, NOT_FOUND))),
                    },
                    None => None,
                };
                let shared = target.as_ref().is_some_and(|f| f.shared);
                if shared {
                    let visible = decide::connection_access(c, &connection_id, &user.principal)?.is_some_and(|a| a.visible());
                    if !manager || !visible {
                        return Ok(Err(ApiError::new(403, FORBIDDEN)));
                    }
                }
                c.execute(
                    "DELETE FROM connection_folder_items WHERE user_id = ? AND connection_id = ?",
                    params![user.id.as_str(), connection_id.as_str()],
                )?;
                if shared || (target.is_none() && manager) {
                    c.execute("DELETE FROM shared_connection_folder_items WHERE connection_id = ?", params![connection_id.as_str()])?;
                }
                match target {
                    Some(f) if f.shared => c.execute(
                        "INSERT INTO shared_connection_folder_items (connection_id, folder_id) VALUES (?, ?)",
                        params![connection_id.as_str(), f.id.as_str()],
                    )?,
                    Some(f) => c.execute(
                        "INSERT INTO connection_folder_items (user_id, connection_id, folder_id) VALUES (?, ?, ?)",
                        params![user.id.as_str(), connection_id.as_str(), f.id.as_str()],
                    )?,
                    None => 0,
                };
                Ok(Ok(()))
            })
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}
