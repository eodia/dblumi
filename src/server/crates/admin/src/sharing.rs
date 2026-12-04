//! `src/api/src/routes/sharing.ts`: who a user can share with. Any
//! authenticated user.

use axum::{extract::State, routing::get, Json, Router};
use dblumi_base::{auth::AuthUser, decide, error::ApiResult, params, AppState};
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/sharing/groups", get(groups))
        .route("/api/v1/sharing/users", get(users))
}

// GET /sharing/groups — all groups the user belongs to + all groups (for admins)
async fn groups(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let groups = state
        .db
        .call(move |c| {
            if user.is_admin() || user.has(decide::MANAGE_CONNECTIONS) {
                c.query_all(r#"select "id", "name", "color" from "groups" where "kind" <> 'admin' order by "name""#, &[], crate::read_group_ref)
            } else {
                // Their own groups, and "all" that everybody is in.
                c.query_all(
                    r#"select "id", "name", "color" from "groups" where "kind" = 'all' or "id" in (select "group_id" from "user_groups" where "user_id" = ?) order by "name""#,
                    params![user.id],
                    crate::read_group_ref,
                )
            }
        })
        .await?;
    Ok(Json(json!({ "groups": groups })))
}

// GET /sharing/users — all users (for sharing purposes)
async fn users(_: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let users = state
        .db
        .call(|c| {
            c.query_all(r#"select "id", "name", "email" from "users" order by "users"."name""#, &[], |s| {
                Ok(json!({
                    "id": s.read::<String, _>(0)?,
                    "name": s.read::<String, _>(1)?,
                    "email": s.read::<String, _>(2)?,
                }))
            })
        })
        .await?;
    Ok(Json(json!({ "users": users })))
}
