//! `src/api/src/routes/admin.ts`: users and groups, administrators only
//! (`authMiddleware` then `adminMiddleware`, before any body validation).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, patch},
    Json, Router,
};
use dblumi_base::{
    auth::UserManager,
    db::{Conn, SqlResult, Statement, Value as SqlValue},
    decide,
    error::ApiResult,
    params, time,
    validate::JsonBody,
    AppState,
};
use serde_json::{json, Value};

use crate::zod::Schema;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/users", get(list_users))
        .route("/api/v1/admin/users/{id}", patch(update_user).delete(delete_user))
        .route("/api/v1/admin/users/{id}/groups", get(user_groups).put(set_user_groups))
        .route("/api/v1/admin/groups", get(list_groups).post(create_group))
        .route("/api/v1/admin/groups/{id}", patch(update_group).delete(delete_group))
        .route("/api/v1/admin/groups/{id}/members", get(group_members).post(add_members))
        .route("/api/v1/admin/groups/{id}/members/{user_id}", delete(remove_member))
}

/// The ad hoc error bodies of these routes: `{ type: 'error', message }`.
fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "type": "error", "message": message }))).into_response()
}

const USER_NOT_FOUND: &str = "Utilisateur introuvable.";
const GROUP_NOT_FOUND: &str = "Groupe introuvable.";

const USER_COLUMNS: &str = r#""id", "email", "name", (select count(*) from "user_groups" where "user_groups"."user_id" = "users"."id" and "user_groups"."group_id" = 'grp-admin'), "avatar_url", "language", "created_at", "updated_at""#;

fn read_user(s: &Statement) -> SqlResult<Value> {
    Ok(json!({
        "id": s.read::<String, _>(0)?,
        "email": s.read::<String, _>(1)?,
        "name": s.read::<String, _>(2)?,
        "isAdmin": s.read::<i64, _>(3)? > 0,
        "avatarUrl": s.read::<Option<String>, _>(4)?,
        "language": s.read::<Option<String>, _>(5)?,
        "createdAt": s.read::<String, _>(6)?,
        "updatedAt": s.read::<String, _>(7)?,
    }))
}

const GROUP_COLUMNS: &str = r#""id", "name", "description", "color", "created_at", "updated_at", "kind""#;

fn read_group(s: &Statement) -> SqlResult<Value> {
    Ok(json!({
        "id": s.read::<String, _>(0)?,
        "name": s.read::<String, _>(1)?,
        "description": s.read::<Option<String>, _>(2)?,
        "color": s.read::<Option<String>, _>(3)?,
        "createdAt": s.read::<String, _>(4)?,
        "updatedAt": s.read::<String, _>(5)?,
        "kind": s.read::<String, _>(6)?,
    }))
}

fn group_kind(c: &Conn, id: &str) -> SqlResult<Option<String>> {
    c.query_opt(r#"select "kind" from "groups" where "id" = ?"#, params![id], |s| s.read::<String, _>(0))
}

fn admin_count(c: &Conn) -> SqlResult<i64> {
    Ok(c.query_opt(r#"select count(*) from "user_groups" where "group_id" = ?"#, params![decide::ADMIN_GROUP], |s| s.read::<i64, _>(0))?
        .unwrap_or(0))
}

fn is_member(c: &Conn, group_id: &str, user_id: &str) -> SqlResult<bool> {
    Ok(c.query_opt(
        r#"select 1 from "user_groups" where "group_id" = ? and "user_id" = ?"#,
        params![group_id, user_id],
        |_| Ok(()),
    )?
    .is_some())
}

const ADMINS_ONLY: &str = "Seul un administrateur peut changer les membres du groupe Administrateurs.";
const LAST_ADMIN: &str = "Il doit rester au moins un administrateur.";
const SYSTEM_GROUP: &str = "Groupe système : impossible de le supprimer.";
const ALL_MEMBERS: &str = "Le groupe Tous contient chaque utilisateur : ses membres ne se modifient pas.";

fn exists(c: &Conn, table: &str, id: &str) -> SqlResult<bool> {
    Ok(c.query_opt(&format!(r#"select "id" from "{table}" where "{table}"."id" = ?"#), params![id], |_| Ok(()))?
        .is_some())
}

/// `set` clauses for the fields present, then `updated_at`.
fn update(c: &Conn, table: &str, id: &str, fields: &[(&str, Option<String>)]) -> SqlResult<()> {
    let mut sets = Vec::new();
    let mut values = Vec::new();
    for (column, value) in fields {
        if let Some(value) = value {
            sets.push(format!(r#""{column}" = ?"#));
            values.push(SqlValue::from(value.as_str()));
        }
    }
    sets.push(r#""updated_at" = ?"#.to_string());
    values.push(SqlValue::from(time::now_iso()));
    values.push(SqlValue::from(id));
    c.execute(&format!(r#"update "{table}" set {} where "{table}"."id" = ?"#, sets.join(", ")), &values)?;
    Ok(())
}

// ── GET /admin/users ─────────────────────────────

async fn list_users(_: UserManager, State(state): State<AppState>) -> ApiResult<Response> {
    let users = state
        .db
        .call(|c| c.query_all(&format!(r#"select {USER_COLUMNS} from "users" order by "users"."created_at""#), &[], read_user))
        .await?;
    Ok(Json(json!({ "users": users })).into_response())
}

// ── PATCH /admin/users/:id ───────────────────────

async fn update_user(
    _: UserManager,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    let mut schema = Schema::new(&body);
    let name = schema.string("name", true, Some(1), Some(100));
    let email = schema.email("email", true);
    schema.finish()?;

    let updated = state
        .db
        .call(move |c| {
            if !exists(c, "users", &id)? {
                return Ok(None);
            }
            update(c, "users", &id, &[("name", name), ("email", email)])?;
            c.query_opt(&format!(r#"select {USER_COLUMNS} from "users" where "users"."id" = ?"#), params![id], read_user)
        })
        .await?;
    Ok(match updated {
        Some(user) => Json(json!({ "user": user })).into_response(),
        None => error(StatusCode::NOT_FOUND, USER_NOT_FOUND),
    })
}

// ── DELETE /admin/users/:id ──────────────────────

async fn delete_user(UserManager(me): UserManager, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    if id == me.id {
        return Ok(error(StatusCode::BAD_REQUEST, "Vous ne pouvez pas supprimer votre propre compte."));
    }
    let me_admin = me.is_admin();
    let deleted = state
        .db
        .call(move |c| {
            if !exists(c, "users", &id)? {
                return Ok(Some(false));
            }
            if is_member(c, decide::ADMIN_GROUP, &id)? && (!me_admin || admin_count(c)? <= 1) {
                return Ok(None);
            }
            // Memberships, connections, saved queries… go with the foreign keys' cascades.
            c.execute(r#"delete from "users" where "users"."id" = ?"#, params![id])?;
            Ok(Some(true))
        })
        .await?;
    Ok(match deleted {
        Some(true) => StatusCode::NO_CONTENT.into_response(),
        Some(false) => error(StatusCode::NOT_FOUND, USER_NOT_FOUND),
        None if me_admin => error(StatusCode::BAD_REQUEST, LAST_ADMIN),
        None => error(StatusCode::FORBIDDEN, "Seul un administrateur peut supprimer un administrateur."),
    })
}

// ── GET /admin/groups ────────────────────────────

async fn list_groups(_: UserManager, State(state): State<AppState>) -> ApiResult<Response> {
    let groups = state
        .db
        .call(|c| {
            c.query_all(
                r#"select "groups"."id", "groups"."name", "groups"."description", "groups"."color", "groups"."created_at", "groups"."updated_at", "groups"."kind", case when "groups"."kind" = 'all' then (select count(*) from "users") else (select count(*) from "user_groups" where "user_groups"."group_id" = "groups"."id") end from "groups" order by case "groups"."kind" when 'admin' then 0 when 'all' then 1 else 2 end, "groups"."created_at""#,
                &[],
                |s| {
                    let mut group = read_group(s)?;
                    group["memberCount"] = json!(s.read::<i64, _>(7)?);
                    Ok(group)
                },
            )
        })
        .await?;
    Ok(Json(json!({ "groups": groups })).into_response())
}

// ── POST /admin/groups ───────────────────────────

async fn create_group(_: UserManager, State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let mut schema = Schema::new(&body);
    let name = schema.string("name", false, Some(1), Some(100));
    let description = schema.string("description", true, None, Some(500));
    let color = schema.string("color", true, None, Some(20));
    schema.finish()?;
    let name = name.unwrap_or_default();

    let created = state
        .db
        .call(move |c| {
            let id = uuid::Uuid::new_v4().to_string();
            let now = time::now_iso();
            c.execute(
                r#"insert into "groups" ("id", "name", "description", "color", "created_at", "updated_at") values (?, ?, ?, ?, ?, ?)"#,
                params![id.as_str(), name, description, color, now.as_str(), now.as_str()],
            )?;
            c.query_opt(&format!(r#"select {GROUP_COLUMNS} from "groups" where "groups"."id" = ?"#), params![id], read_group)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "group": created }))).into_response())
}

// ── PATCH /admin/groups/:id ──────────────────────

async fn update_group(
    _: UserManager,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    let mut schema = Schema::new(&body);
    let name = schema.string("name", true, Some(1), Some(100));
    let description = schema.string("description", true, None, Some(500));
    let color = schema.string("color", true, None, Some(20));
    schema.finish()?;

    let updated = state
        .db
        .call(move |c| {
            if !exists(c, "groups", &id)? {
                return Ok(None);
            }
            update(c, "groups", &id, &[("name", name), ("description", description), ("color", color)])?;
            c.query_opt(&format!(r#"select {GROUP_COLUMNS} from "groups" where "groups"."id" = ?"#), params![id], read_group)
        })
        .await?;
    Ok(match updated {
        Some(group) => Json(json!({ "group": group })).into_response(),
        None => error(StatusCode::NOT_FOUND, GROUP_NOT_FOUND),
    })
}

// ── DELETE /admin/groups/:id ─────────────────────

async fn delete_group(_: UserManager, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let deleted = state
        .db
        .call(move |c| {
            match group_kind(c, &id)?.as_deref() {
                None => return Ok(Some(false)),
                Some("custom") => {}
                Some(_) => return Ok(None),
            }
            c.execute(r#"delete from "groups" where "groups"."id" = ?"#, params![id])?;
            Ok(Some(true))
        })
        .await?;
    Ok(match deleted {
        Some(true) => StatusCode::NO_CONTENT.into_response(),
        Some(false) => error(StatusCode::NOT_FOUND, GROUP_NOT_FOUND),
        None => error(StatusCode::BAD_REQUEST, SYSTEM_GROUP),
    })
}

// ── GET /admin/groups/:id/members ────────────────

async fn group_members(_: UserManager, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let members = state
        .db
        .call(move |c| {
            let Some(kind) = group_kind(c, &id)? else {
                return Ok(None);
            };
            let read = |s: &Statement| {
                Ok(json!({
                    "id": s.read::<String, _>(0)?,
                    "email": s.read::<String, _>(1)?,
                    "name": s.read::<String, _>(2)?,
                    "avatarUrl": s.read::<Option<String>, _>(3)?,
                }))
            };
            if kind == "all" {
                return c.query_all(r#"select "id", "email", "name", "avatar_url" from "users" order by "name""#, &[], read).map(Some);
            }
            c.query_all(
                r#"select "users"."id", "users"."email", "users"."name", "users"."avatar_url" from "user_groups" inner join "users" on "user_groups"."user_id" = "users"."id" where "user_groups"."group_id" = ? order by "users"."name""#,
                params![id],
                read,
            )
            .map(Some)
        })
        .await?;
    Ok(match members {
        Some(members) => Json(json!({ "members": members })).into_response(),
        None => error(StatusCode::NOT_FOUND, GROUP_NOT_FOUND),
    })
}

// ── POST /admin/groups/:id/members ───────────────

async fn add_members(
    UserManager(me): UserManager,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    let mut schema = Schema::new(&body);
    let user_ids = schema.string_array("userIds", Some(1));
    schema.finish()?;
    let user_ids = user_ids.unwrap_or_default();

    let found = state
        .db
        .call(move |c| {
            match group_kind(c, &id)?.as_deref() {
                None => return Ok(Err(error(StatusCode::NOT_FOUND, GROUP_NOT_FOUND))),
                Some("all") => return Ok(Err(error(StatusCode::BAD_REQUEST, ALL_MEMBERS))),
                Some("admin") if !me.is_admin() => return Ok(Err(error(StatusCode::FORBIDDEN, ADMINS_ONLY))),
                _ => {}
            }
            // Unknown users are skipped, existing memberships kept.
            for user_id in &user_ids {
                if !exists(c, "users", user_id)? {
                    continue;
                }
                let member = c.query_opt(
                    r#"select "user_id", "group_id" from "user_groups" where ("user_groups"."group_id" = ? and "user_groups"."user_id" = ?)"#,
                    params![id.as_str(), user_id.as_str()],
                    |_| Ok(()),
                )?;
                if member.is_none() {
                    c.execute(
                        r#"insert into "user_groups" ("user_id", "group_id") values (?, ?)"#,
                        params![user_id.as_str(), id.as_str()],
                    )?;
                }
            }
            Ok(Ok(()))
        })
        .await?;
    Ok(match found {
        Ok(()) => (StatusCode::CREATED, Json(json!({ "success": true }))).into_response(),
        Err(res) => res,
    })
}

// ── DELETE /admin/groups/:id/members/:userId ─────

async fn remove_member(
    UserManager(me): UserManager,
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let removed = state
        .db
        .call(move |c| {
            match group_kind(c, &id)?.as_deref() {
                Some("all") => return Ok(Err(error(StatusCode::BAD_REQUEST, ALL_MEMBERS))),
                Some("admin") if !me.is_admin() => return Ok(Err(error(StatusCode::FORBIDDEN, ADMINS_ONLY))),
                _ => {}
            }
            if !is_member(c, &id, &user_id)? {
                return Ok(Err(error(StatusCode::NOT_FOUND, "Membre introuvable dans ce groupe.")));
            }
            if id == decide::ADMIN_GROUP && admin_count(c)? <= 1 {
                return Ok(Err(error(StatusCode::BAD_REQUEST, LAST_ADMIN)));
            }
            c.execute(
                r#"delete from "user_groups" where ("user_groups"."group_id" = ? and "user_groups"."user_id" = ?)"#,
                params![id.as_str(), user_id.as_str()],
            )?;
            Ok(Ok(()))
        })
        .await?;
    Ok(match removed {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(res) => res,
    })
}

// ── GET /admin/users/:id/groups ──────────────────

async fn user_groups(_: UserManager, State(state): State<AppState>, Path(user_id): Path<String>) -> ApiResult<Response> {
    let groups = state
        .db
        .call(move |c| {
            c.query_all(
                r#"select "groups"."id", "groups"."name", "groups"."color", "groups"."kind" from "user_groups" inner join "groups" on "user_groups"."group_id" = "groups"."id" where "user_groups"."user_id" = ?"#,
                params![user_id],
                |s| {
                    let mut g = crate::read_group_ref(s)?;
                    g["kind"] = json!(s.read::<String, _>(3)?);
                    Ok(g)
                },
            )
        })
        .await?;
    Ok(Json(json!({ "groups": groups })).into_response())
}

// ── PUT /admin/users/:id/groups ──────────────────

async fn set_user_groups(
    UserManager(me): UserManager,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    let mut schema = Schema::new(&body);
    let group_ids = schema.string_array("groupIds", None);
    schema.finish()?;
    let group_ids = group_ids.unwrap_or_default();

    // "all" is implicit and never stored.
    let ids: Vec<String> = group_ids.iter().filter(|g| g.as_str() != decide::ALL_GROUP).cloned().collect();
    let outcome = state
        .db
        .call(move |c| {
            let was_admin = is_member(c, decide::ADMIN_GROUP, &user_id)?;
            let will_be_admin = ids.iter().any(|g| g == decide::ADMIN_GROUP);
            if was_admin != will_be_admin {
                if !me.is_admin() {
                    return Ok(Err(error(StatusCode::FORBIDDEN, ADMINS_ONLY)));
                }
                if was_admin && admin_count(c)? <= 1 {
                    return Ok(Err(error(StatusCode::BAD_REQUEST, LAST_ADMIN)));
                }
            }
            // Statement after statement, without a transaction, as Node does: an
            // unknown user or group fails on its foreign key after the delete.
            c.execute(r#"delete from "user_groups" where "user_groups"."user_id" = ?"#, params![user_id.as_str()])?;
            for group_id in &ids {
                c.execute(
                    r#"insert into "user_groups" ("user_id", "group_id") values (?, ?) on conflict do nothing"#,
                    params![user_id.as_str(), group_id.as_str()],
                )?;
            }
            Ok(Ok(()))
        })
        .await?;
    if let Err(res) = outcome {
        return Ok(res);
    }
    Ok(Json(json!({ "groupIds": group_ids })).into_response())
}
