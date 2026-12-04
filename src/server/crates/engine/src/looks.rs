//! A table's or a database's own colour and pictogram in the explorer
//! (`/api/v1/connections/:id/table-looks`); a database's look has an empty table name.
//! Everyone who may use the connection sees them; its managers set them.

use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use dblumi_base::{auth::AuthUser, params, time, validate::JsonBody, ApiError, AppState};
use serde_json::json;

use crate::catalog;
use crate::connections::{nullable_string, ICON_MAX};
use crate::problem;
use crate::zod::Zod;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/connections/{id}/table-looks", get(list).put(put))
}

type HandlerResult = Result<Response, ApiError>;

async fn list(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> HandlerResult {
    if catalog::get_accessible_row(&state, &id, &user.id).await.is_err() {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let looks = state
        .db
        .call(move |c| {
            c.query_all(
                r#"SELECT "database", "table_name", "color", "icon" FROM "table_looks" WHERE "connection_id" = ? ORDER BY "database", "table_name""#,
                params![id.as_str()],
                |s| {
                    let database: String = s.read(0)?;
                    Ok(json!({
                        "database": if database.is_empty() { None } else { Some(database) },
                        "table": s.read::<String, _>(1)?,
                        "color": s.read::<Option<String>, _>(2)?,
                        "icon": s.read::<Option<String>, _>(3)?,
                    }))
                },
            )
        })
        .await?;
    Ok(Json(json!({ "looks": looks })).into_response())
}

/// Sets a table's look, or a database's without `table`; without colour nor pictogram, it gets its default look back.
async fn put(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> HandlerResult {
    let mut z = Zod::new(&body);
    let table = nullable_string(&mut z, "table", 512).flatten();
    let database = nullable_string(&mut z, "database", 512).flatten();
    let color = nullable_string(&mut z, "color", 20).flatten();
    let icon = nullable_string(&mut z, "icon", ICON_MAX).flatten();
    z.finish()?;
    if !catalog::can_manage_connection(&state, &id, &user.id).await? {
        return Ok(problem(404, "Connexion introuvable."));
    }
    let (table, database) = (table.unwrap_or_default(), database.unwrap_or_default());
    if table.is_empty() && database.is_empty() {
        return Ok(problem(400, "Indiquez une table ou une base."));
    }
    let (color, icon) = (color.filter(|s| !s.is_empty()), icon.filter(|s| !s.is_empty()));
    let look = json!({ "database": if database.is_empty() { None } else { Some(database.clone()) }, "table": table, "color": color, "icon": icon });
    state
        .db
        .call(move |c| {
            c.execute(
                r#"DELETE FROM "table_looks" WHERE "connection_id" = ? AND "database" = ? AND "table_name" = ?"#,
                params![id.as_str(), database.as_str(), table.as_str()],
            )?;
            if color.is_some() || icon.is_some() {
                c.execute(
                    r#"INSERT INTO "table_looks" ("connection_id", "database", "table_name", "color", "icon", "updated_at") VALUES (?, ?, ?, ?, ?, ?)"#,
                    params![id.as_str(), database.as_str(), table.as_str(), color, icon, time::now_iso()],
                )?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "look": look })).into_response())
}