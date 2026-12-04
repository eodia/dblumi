//! Administration (users, groups) and sharing routes: `src/api/src/routes/admin.ts`
//! and `src/api/src/routes/sharing.ts`.

mod admin;
mod perms;
mod sharing;
mod zod;

use axum::Router;
use dblumi_base::{
    db::{SqlResult, Statement},
    AppState,
};
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new().merge(admin::routes()).merge(perms::routes()).merge(sharing::routes())
}

/// `{ id, name, color }`, the short form of a group.
fn read_group_ref(s: &Statement) -> SqlResult<Value> {
    Ok(json!({
        "id": s.read::<String, _>(0)?,
        "name": s.read::<String, _>(1)?,
        "color": s.read::<Option<String>, _>(2)?,
    }))
}
